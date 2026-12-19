//! The session and its backends: one live session, the per-kind half, and the PTY input
//! adapter.
//!
//! Split out of `capabilities::terminal` as a pure move; the parent imports the items its
//! registry and tests use.

use super::*;

/// One live session.
pub(super) struct Session {
    pub(super) id: SessionId,
    pub(super) kind: Kind,
    /// The door that opened the session.
    pub(super) holder: Holder,
    /// The task that owns this session, when it was created under one. Attribution only: the
    /// working transaction and ownership checks live in the task store.
    pub(super) task_id: Option<String>,
    /// What the session is for, when its creator declared it.
    pub(super) goal: Option<Goal>,
    /// The program the session runs: the shell of a PTY, or `user@host:port` for SSH.
    pub(super) shell: String,
    /// When the session was created, on the device's clock.
    pub(super) started_at_ms: u64,
    /// The backend-specific half. The shared paths reach it through [`Backend::write_handle`] and
    /// [`Backend::close`], so a new kind does not change them.
    pub(super) backend: Backend,
    /// One write at a time. Set while a writer task owns the input; the task clears it when it
    /// returns. A timed-out blocking task keeps it set, so another write fails fast instead of
    /// parking behind a queue that is not moving.
    pub(super) write_gate: Arc<AtomicBool>,
    pub(super) output: Arc<Mutex<Output>>,
    pub(super) rows: u16,
    pub(super) cols: u16,
    pub(super) last_active_ms: u64,
}

/// What one live session runs.
pub(super) enum Backend {
    /// A portable-pty master and the shell behind it.
    Pty(PtyBackend),
    /// A remote shell over SSH.
    Ssh(SshBackend),
    /// An open serial port.
    Serial(SerialBackend),
}

/// The pseudo-terminal-specific half of a session.
pub(super) struct PtyBackend {
    /// The master, kept for resize. The reader has its own duplicated descriptor.
    pub(super) master: Box<dyn MasterPty + Send>,
    /// The input half, shared so a write does not hold the session map while it blocks.
    pub(super) writer: Arc<Mutex<Box<dyn Write + Send>>>,
    /// The child, shared with the reader so a natural exit is reaped instead of lingering.
    pub(super) child: Arc<Mutex<Box<dyn Child + Send + Sync>>>,
    /// The direct child's pid, captured at spawn. On Unix portable-pty starts the child with
    /// `setsid()`, so this is also the session id its descendants inherit.
    pub(super) pid: Option<u32>,
}

/// The SSH-specific half of a session.
pub(super) struct SshBackend {
    /// The connection and its writing half.
    pub(super) session: Arc<ssh::SshSession>,
    /// The task draining the channel into the shared ring; aborted when the session is dropped.
    pub(super) reader: Option<tokio::task::JoinHandle<()>>,
}

/// The input half a shared write path sends its payload to.
pub(super) enum WriteHandle {
    /// A blocking writer: a portable-pty master or a serial port.
    Blocking(Arc<Mutex<Box<dyn Write + Send>>>),
    /// A remote shell's channel.
    Ssh(Arc<ssh::SshSession>),
}

/// Whether a Windows console needs the caller's line endings normalized.
///
/// A Windows ConPTY is not a terminal with a line discipline: its input pipe carries KEYSTROKES,
/// and the RETURN key is CR (0x0D). A bare LF (0x0A) is Ctrl+J, which PowerShell's line editor
/// reads as "add a line" (it draws a continuation prompt) and which a console's cooked read does
/// not treat as a submitted line at all. A Unix pty has a line discipline where LF and CR both end
/// a line, so its bytes are the caller's bytes and nothing is rewritten there.
const REWRITE_CONSOLE_LINE_ENDINGS: bool = cfg!(windows);

/// The PTY master's input half, with a Windows console's line-ending rule applied.
///
/// The rule lives HERE, on the PTY backend's own writer, because this is the one place that knows
/// the bytes are going to a console. The shared write handle is also the serial backend's writer,
/// and a serial line carries binary traffic a translation would corrupt; the SSH backend is a
/// byte stream for the same reason.
pub(super) struct PtyInput {
    /// The portable-pty master's own writer.
    pub(super) inner: Box<dyn Write + Send>,
    /// Whether the last CALLER byte consumed was a CR, so the LF of a CRLF pair split across two
    /// writes is still recognized as that pair's second half.
    pub(super) last_was_cr: bool,
    /// Whether the console rule applies: `cfg!(windows)` in a session. Tests force it on every
    /// platform, so the rule is proved where the code is built even though the console is Windows.
    pub(super) rewrite: bool,
}

impl PtyInput {
    /// Wrap a portable-pty master's writer.
    pub(super) fn new(inner: Box<dyn Write + Send>) -> PtyInput {
        PtyInput {
            inner,
            last_was_cr: false,
            rewrite: REWRITE_CONSOLE_LINE_ENDINGS,
        }
    }
}

impl Write for PtyInput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.rewrite {
            // A Unix pty ends a line on LF and on CR alike, so the caller's bytes are the bytes.
            return self.inner.write(bytes);
        }
        // The console reads RETURN as CR, so every line ending is delivered as exactly one CR: a
        // lone LF becomes CR, a lone CR stays CR, and the LF of a CRLF pair is dropped because its
        // CR already submitted the line (a leftover LF would be Ctrl+J, a continuation line, not a
        // second RETURN).
        let mut translated = Vec::with_capacity(bytes.len());
        // `source[i]` is the caller byte that produced `translated[i]`. The answer below is in
        // CALLER bytes, and a dropped LF produces none, so the caller buffer must never be indexed
        // with the master's count.
        let mut source = Vec::with_capacity(bytes.len());
        let mut preceded_by_cr = self.last_was_cr;
        for (index, &byte) in bytes.iter().enumerate() {
            match byte {
                b'\r' => {
                    translated.push(b'\r');
                    source.push(index);
                    preceded_by_cr = true;
                }
                // The LF of a CRLF pair: its CR is already the RETURN.
                b'\n' if preceded_by_cr => preceded_by_cr = false,
                b'\n' => {
                    translated.push(b'\r');
                    source.push(index);
                    preceded_by_cr = false;
                }
                other => {
                    translated.push(other);
                    source.push(index);
                    preceded_by_cr = false;
                }
            }
        }

        // Keep writing until the master has taken everything (the caller's `write_all` would
        // otherwise just call this again), so a short write is answered as the caller prefix that
        // really reached it.
        let mut accepted = 0;
        let mut failure = None;
        while accepted < translated.len() {
            match self.inner.write(&translated[accepted..]) {
                Ok(0) => break,
                // A writer that over-reports is broken, but the count is its number, not ours:
                // clamp it before it can index `source`.
                Ok(written) => accepted = (accepted + written).min(translated.len()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }

        // When everything was written the dropped LFs at the end were consumed too; otherwise the
        // answer stops at the last caller byte whose rewritten byte was accepted.
        let consumed = if accepted == translated.len() {
            bytes.len()
        } else if accepted == 0 {
            0
        } else {
            source[accepted - 1] + 1
        };
        if consumed > 0 {
            self.last_was_cr = bytes[consumed - 1] == b'\r';
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(consumed),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl Backend {
    /// The input half a write should use.
    pub(super) fn write_handle(&self) -> WriteHandle {
        match self {
            Backend::Pty(backend) => WriteHandle::Blocking(Arc::clone(&backend.writer)),
            Backend::Ssh(backend) => WriteHandle::Ssh(Arc::clone(&backend.session)),
            Backend::Serial(backend) => WriteHandle::Blocking(Arc::clone(&backend.writer)),
        }
    }

    /// The direct child's pid: a PTY has one; a remote shell and a serial line have none.
    pub(super) fn pid(&self) -> Option<u32> {
        match self {
            Backend::Pty(backend) => backend.pid,
            Backend::Ssh(_) | Backend::Serial(_) => None,
        }
    }

    /// The kind-specific teardown, called once by [`Session::drop`] after the output is marked
    /// closed.
    pub(super) fn close(&mut self) {
        match self {
            Backend::Pty(backend) => backend.close(),
            Backend::Ssh(backend) => {
                // Ask the server to close the channel when a runtime is available; the dropped
                // connection handle ends the transport either way.
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    let session = Arc::clone(&backend.session);
                    handle.spawn(async move {
                        let _ = session.close().await;
                    });
                }
                if let Some(reader) = backend.reader.take() {
                    reader.abort();
                }
            }
            Backend::Serial(backend) => {
                // A serial session has no child to kill and no transport to ask: the output's
                // `closed` flag (set by `Session::drop` before this call) stops the reader. Joining
                // it waits at most one `SERIAL_READ_TIMEOUT` and guarantees the reader's cloned
                // handle is closed, so the port's exclusive lock is gone when `close` returns.
                if let Some(reader) = backend.reader.take() {
                    let _ = reader.join();
                }
            }
        }
    }
}

impl PtyBackend {
    /// Kill the shell and the descendants its session id reaches.
    pub(super) fn close(&mut self) {
        // Killing the direct child is not enough on Unix: a background job (`sleep 30 &`) has the
        // child's session id but its own process group, so it survives both the child's death and a
        // plain `killpg`. The session scan is what closes it — but only while the pid is still ours.
        // A pid the reader reaped earlier may have been recycled, and signalling a recycled process
        // group is a use-after-reap hazard (the old agent's round-50). The reader takes the same
        // child lock when it sees a natural exit, so exactly one of the two paths closes the session.
        let mut child = lock(&self.child);
        match child.try_wait() {
            Ok(None) => {
                close_session(self.pid);
                let _ = child.kill();
                let _ = child.wait();
            }
            Ok(Some(_)) => {
                // `try_wait` just reaped the shell; the pid was ours until this call and cannot have
                // been recycled before the scan that follows.
                close_session(self.pid);
            }
            Err(_) => {
                // The reader reaped the shell earlier; its pid may now belong to another process, so
                // neither its group nor its session id is safe to signal. The reader's natural-exit
                // path killed the session's descendants before reaping it.
            }
        }
    }
}

impl Session {
    /// The current output cursor, as a new client would start from if it wants only new bytes.
    pub(super) fn cursor(&self) -> u64 {
        lock(&self.output).ring.total()
    }

    /// Whether the session is still producing and has not been closed.
    pub(super) fn alive(&self) -> bool {
        let output = lock(&self.output);
        !output.eof && !output.closed
    }

    /// The input half a shared write path sends its payload to.
    pub(super) fn write_handle(&self) -> WriteHandle {
        self.backend.write_handle()
    }

    /// The direct child's pid, if the backend has one.
    pub(super) fn pid(&self) -> Option<u32> {
        self.backend.pid()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Tell the reader to stop before the backend tears down: on Windows the PTY reader polls
        // this flag and must not keep reading a console that is going away, and the SSH reader task
        // is aborted once the flag is visible.
        lock(&self.output).closed = true;
        self.backend.close();
    }
}

/// The line-ending rule the PTY writer applies on a Windows console.
///
/// These tests run on every target with the rule forced on, so it is proved where the code is
/// built even though the console it serves is a Windows one; the real console is reached by
/// [`windows_tests`].
#[cfg(test)]
mod console_line_endings {
    use super::*;

    /// A sink that keeps what it was given and can accept only a prefix, stall once, or fail once.
    struct Recorder {
        bytes: Arc<Mutex<Vec<u8>>>,
        /// The most bytes one `write` accepts; `usize::MAX` accepts everything.
        limit: usize,
        /// Return `Ok(0)` once before writing anything.
        zero_once: bool,
        /// Return this error once before writing anything.
        fail_once: Option<io::ErrorKind>,
        /// Report one byte more than the slice held, once: a broken writer, not a broken caller.
        over_report_once: bool,
    }

    impl Recorder {
        fn new(limit: usize) -> (Recorder, Arc<Mutex<Vec<u8>>>) {
            let bytes = Arc::new(Mutex::new(Vec::new()));
            (
                Recorder {
                    bytes: Arc::clone(&bytes),
                    limit,
                    zero_once: false,
                    fail_once: None,
                    over_report_once: false,
                },
                bytes,
            )
        }
    }

    impl Write for Recorder {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if let Some(kind) = self.fail_once.take() {
                return Err(io::Error::from(kind));
            }
            if self.zero_once {
                self.zero_once = false;
                return Ok(0);
            }
            let written = bytes.len().min(self.limit);
            lock(&self.bytes).extend_from_slice(&bytes[..written]);
            if self.over_report_once {
                self.over_report_once = false;
                return Ok(bytes.len() + 1);
            }
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A writer with the console rule forced on, whatever the host, and the bytes it sent.
    fn writer(limit: usize) -> (PtyInput, Arc<Mutex<Vec<u8>>>) {
        let (recorder, bytes) = Recorder::new(limit);
        (
            PtyInput {
                inner: Box::new(recorder),
                last_was_cr: false,
                rewrite: true,
            },
            bytes,
        )
    }

    /// A bare LF is the RETURN a Windows console runs a line with.
    #[test]
    fn a_bare_lf_becomes_a_cr() {
        let (mut writer, bytes) = writer(usize::MAX);
        assert_eq!(writer.write(b"exit 7\n").unwrap(), 7);
        assert_eq!(*lock(&bytes), b"exit 7\r");
    }

    /// A CRLF pair submits once: its CR is the RETURN and its LF is not a second one.
    #[test]
    fn a_crlf_pair_submits_once() {
        let (mut writer, bytes) = writer(usize::MAX);
        assert_eq!(writer.write(b"exit 7\r\n").unwrap(), 8);
        assert_eq!(*lock(&bytes), b"exit 7\r");
    }

    /// A CR on its own is already RETURN and is never rewritten.
    #[test]
    fn a_lone_cr_is_untouched() {
        let (mut writer, bytes) = writer(usize::MAX);
        writer.write_all(b"exit 7\r").unwrap();
        assert_eq!(*lock(&bytes), b"exit 7\r");
    }

    /// The pair is judged across writes: CR then LF is one pair, not a CR and a lone LF.
    #[test]
    fn a_pair_split_across_two_writes_is_one_pair() {
        let (mut writer, bytes) = writer(usize::MAX);
        writer.write_all(b"exit\r").unwrap();
        writer.write_all(b"\n").unwrap();
        assert_eq!(*lock(&bytes), b"exit\r");
    }

    /// Two LFs are two lines, not one pair: the pair is judged on the bytes the CALLER wrote.
    #[test]
    fn two_lfs_are_two_returns() {
        let (mut writer, bytes) = writer(usize::MAX);
        writer.write_all(b"\n\n").unwrap();
        assert_eq!(*lock(&bytes), b"\r\r");
    }

    /// An empty write changes nothing, including the pair state.
    #[test]
    fn an_empty_write_keeps_the_pair_state() {
        let (mut writer, bytes) = writer(usize::MAX);
        writer.write_all(b"\r").unwrap();
        assert_eq!(writer.write(b"").unwrap(), 0);
        writer.write_all(b"\n").unwrap();
        assert_eq!(*lock(&bytes), b"\r");
    }

    /// A short write answers in CALLER bytes, and the retry continues where the master stopped.
    #[test]
    fn a_short_write_answers_in_caller_bytes() {
        let (mut writer, bytes) = writer(1);
        // The master takes one byte at a time; the second LF is still a second RETURN.
        writer.write_all(b"\n\nX").unwrap();
        assert_eq!(*lock(&bytes), b"\r\rX");
    }

    /// A stalled write does not forget that the previous caller byte was a CR.
    #[test]
    fn a_zero_progress_write_keeps_the_pair_state() {
        let (mut recorder, bytes) = Recorder::new(usize::MAX);
        recorder.zero_once = true;
        let mut writer = PtyInput {
            inner: Box::new(recorder),
            last_was_cr: true,
            rewrite: true,
        };
        assert_eq!(writer.write(b"x").unwrap(), 0);
        writer.write_all(b"\n").unwrap();
        assert_eq!(*lock(&bytes), b"", "the LF is still the CR's pair");
    }

    /// A failed write does not forget that the previous caller byte was a CR.
    #[test]
    fn a_failed_write_keeps_the_pair_state() {
        let (mut recorder, bytes) = Recorder::new(usize::MAX);
        recorder.fail_once = Some(io::ErrorKind::BrokenPipe);
        let mut writer = PtyInput {
            inner: Box::new(recorder),
            last_was_cr: true,
            rewrite: true,
        };
        assert_eq!(
            writer.write(b"x").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        writer.write_all(b"\n").unwrap();
        assert_eq!(*lock(&bytes), b"", "the LF is still the CR's pair");
    }

    /// An interrupted write is retried inside the adapter, as `write_all` would retry it.
    #[test]
    fn an_interrupted_write_is_retried() {
        let (mut recorder, bytes) = Recorder::new(usize::MAX);
        recorder.fail_once = Some(io::ErrorKind::Interrupted);
        let mut writer = PtyInput {
            inner: Box::new(recorder),
            last_was_cr: false,
            rewrite: true,
        };
        writer.write_all(b"x").unwrap();
        assert_eq!(*lock(&bytes), b"x");
    }

    /// A writer that reports more bytes than it was given cannot make the adapter index past the
    /// caller's buffer.
    #[test]
    fn an_over_reported_write_cannot_index_past_the_caller_buffer() {
        let (mut recorder, bytes) = Recorder::new(usize::MAX);
        recorder.over_report_once = true;
        let mut writer = PtyInput {
            inner: Box::new(recorder),
            last_was_cr: false,
            rewrite: true,
        };
        assert_eq!(writer.write(b"\n").unwrap(), 1);
        assert_eq!(*lock(&bytes), b"\r");
    }

    /// The registry's 1024-byte chunking does not turn two LFs into one pair.
    #[test]
    fn the_chunk_boundary_preserves_two_lfs() {
        let (mut writer, bytes) = writer(usize::MAX);
        let mut payload = vec![b'x'; WRITE_CHUNK_BYTES - 1];
        payload.extend_from_slice(b"\n\n");
        write_chunks(
            &mut writer,
            &payload,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
        let mut expected = vec![b'x'; WRITE_CHUNK_BYTES - 1];
        expected.extend_from_slice(b"\r\r");
        assert_eq!(*lock(&bytes), expected);
    }

    /// A CRLF split exactly at the chunk boundary is still one pair.
    #[test]
    fn a_pair_split_at_the_chunk_boundary_is_one_pair() {
        let (mut writer, bytes) = writer(usize::MAX);
        let mut payload = vec![b'x'; WRITE_CHUNK_BYTES - 1];
        payload.extend_from_slice(b"\r\n");
        write_chunks(
            &mut writer,
            &payload,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
        let mut expected = vec![b'x'; WRITE_CHUNK_BYTES - 1];
        expected.push(b'\r');
        assert_eq!(*lock(&bytes), expected);
    }

    /// On Unix the caller's bytes reach the master exactly as they were written.
    #[cfg(unix)]
    #[test]
    fn a_unix_pty_takes_the_callers_bytes_unchanged() {
        let (recorder, bytes) = Recorder::new(usize::MAX);
        let mut writer = PtyInput::new(Box::new(recorder));
        writer.write_all(b"exit 7\n").unwrap();
        writer.write_all(b"exit 7\r\n").unwrap();
        assert_eq!(*lock(&bytes), b"exit 7\nexit 7\r\n");
    }

    /// On Windows a bare LF reaches the master as the RETURN key.
    #[cfg(windows)]
    #[test]
    fn a_windows_pty_takes_a_bare_lf_as_the_return_key() {
        let (recorder, bytes) = Recorder::new(usize::MAX);
        let mut writer = PtyInput::new(Box::new(recorder));
        writer.write_all(b"exit 7\n").unwrap();
        writer.write_all(b"exit 7\r\n").unwrap();
        assert_eq!(*lock(&bytes), b"exit 7\rexit 7\r");
    }
}
