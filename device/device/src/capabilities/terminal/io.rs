//! The terminal capability's I/O plumbing: the reader thread that drains a session into its
//! ring, the child-status parser, the write gate and the chunked writer.
//!
//! Split out of `capabilities::terminal` as a pure move. The parent imports the items its
//! registry and tests use; the inline `end_facts` test module came along with the code it proves.
//! The module is named `io`, so it and its siblings import `std::io` explicitly: the parent can
//! no longer bind that name itself.

use super::*;
use std::io;

/// The reader thread: drain the master into the ring, notice a natural exit, and stop on close.
pub(super) fn drain_reader(
    mut reader: Box<dyn Read + Send>,
    output: Arc<Mutex<Output>>,
    child: Arc<Mutex<Box<dyn Child + Send + Sync>>>,
    pid: Option<u32>,
) {
    let mut buffer = [0u8; READ_CHUNK_BYTES];
    let mut child_exited = false;
    let mut status: Option<portable_pty::ExitStatus> = None;
    loop {
        if lock(&output).closed {
            return;
        }
        match reader.read(&mut buffer) {
            Ok(0) => {
                child_exited = true;
                break;
            }
            Ok(n) => {
                let mut output = lock(&output);
                output.push(&buffer[..n]);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                // The patched ConPTY reader reports no data this way, and the pipe never EOFs while
                // the HPCON lives. Poll the child instead: a natural exit ends the drain after the
                // bytes already buffered have been read. `try_wait` consumes the status, so keep it.
                if child_exited {
                    break;
                }
                let mut child = lock(&child);
                match child.try_wait() {
                    Ok(Some(exit)) => {
                        status = Some(exit);
                        child_exited = true;
                    }
                    Err(_) => child_exited = true,
                    Ok(None) => {
                        drop(child);
                        thread::sleep(Duration::from_millis(WOULD_BLOCK_POLL_MS));
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => {
                child_exited = true;
                break;
            }
        }
    }

    if child_exited {
        // A natural exit is reaped here; waiting for the sweeper would leave a zombie for up to half
        // an hour. Before reaping, close the session's descendants while the pid is still the
        // shell's — but only if this is a natural exit, not an explicit close: the child lock makes
        // the check and the close one step, and `Session::drop` takes the same lock before its
        // `try_wait`, so exactly one path closes the session while the pid is still ours.
        let mut child_guard = lock(&child);
        if !lock(&output).closed {
            close_session(pid);
        }
        // The ConPTY would-block path may have reaped the child already; this call then has no status
        // to give, and the one captured above is the child's own.
        if status.is_none() {
            if let Ok(Some(exit)) = child_guard.try_wait() {
                status = Some(exit);
            }
        }
        drop(child_guard);
        // The Unix master can report EOF before `try_wait` sees the exit: a shell closes its pty
        // handle a moment before it is reaped. A single poll at EOF then leaves `status` empty, and
        // this is the only place that writes `Output::end` — so the view would report `alive: false`
        // with no exit code for ever. Keep polling briefly for the status already on its way; the
        // bound stops a child that outlives its pty from holding the reader.
        if status.is_none() {
            let deadline = Instant::now() + Duration::from_millis(EXIT_STATUS_GRACE_MS);
            loop {
                let polled = {
                    let mut child = lock(&child);
                    child.try_wait()
                };
                match polled {
                    Ok(Some(exit)) => {
                        status = Some(exit);
                        break;
                    }
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            break;
                        }
                        thread::sleep(Duration::from_millis(EXIT_STATUS_POLL_MS));
                    }
                    Err(_) => break, // another path reaped the child; no status is obtainable
                }
            }
        }
    }
    let end = status.as_ref().map(exit_facts).unwrap_or_default();
    let mut output = lock(&output);
    output.end = end;
    output.finish();
}

/// Split a reaped child's status into the end facts the wire carries.
///
/// `portable-pty` 0.8.1 exposes `success()` and `exit_code()`, but its `signal` field is private and
/// has no accessor. Its `Display` is therefore the only public way to tell a signal death from a
/// nonzero exit: the crate writes `Terminated by <signal>` for the former and `Exited with code <n>`
/// for the latter. Without that distinction a shell killed by a signal would be reported with the
/// crate's synthetic code 1, which is an invented code. A serial or SSH session has no child and
/// never reaches this function.
fn exit_facts(status: &portable_pty::ExitStatus) -> EndFacts {
    let rendered = status.to_string();
    if let Some(signal) = rendered.strip_prefix("Terminated by ") {
        EndFacts {
            exit_code: None,
            signal: Some(signal.to_owned()),
        }
    } else {
        EndFacts {
            exit_code: i32::try_from(status.exit_code()).ok(),
            signal: None,
        }
    }
}

/// Clears a session's write gate when its blocking writer task ends, including on panic.
pub(super) struct WriteGate(pub(super) Arc<AtomicBool>);

impl Drop for WriteGate {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Write `bytes` in chunks, stopping as soon as `deadline` has passed.
///
/// `write_all` on a PTY master blocks when the line-discipline queue is full, so the deadline is
/// checked between chunks rather than inside a syscall. The caller's `tokio::time::timeout` bounds
/// the call; this check keeps an abandoned task from writing megabytes after the client was told the
/// write did not finish.
pub(super) fn write_chunks(
    writer: &mut (dyn Write + Send),
    bytes: &[u8],
    deadline: Instant,
) -> io::Result<()> {
    let mut offset = 0;
    while offset < bytes.len() {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the write deadline elapsed",
            ));
        }
        let end = (offset + WRITE_CHUNK_BYTES).min(bytes.len());
        writer.write_all(&bytes[offset..end])?;
        writer.flush()?;
        offset = end;
    }
    Ok(())
}

#[cfg(test)]
mod end_facts {
    use super::*;

    /// A child that exits with a code keeps that code and has no signal.
    #[test]
    fn an_exit_code_is_reported_and_no_signal_is_invented() {
        let facts = exit_facts(&portable_pty::ExitStatus::with_exit_code(7));
        assert_eq!(facts.exit_code, Some(7), "the child's own code is reported");
        assert_eq!(facts.signal, None, "a plain exit has no signal");
    }

    /// Zero is a code, not the absence of one.
    #[test]
    fn a_zero_exit_code_is_reported_as_zero() {
        let facts = exit_facts(&portable_pty::ExitStatus::with_exit_code(0));
        assert_eq!(facts.exit_code, Some(0));
        assert_eq!(facts.signal, None);
    }

    /// A signal death is read from the Display prefix, not from the crate's synthetic code 1.
    #[test]
    fn a_signal_death_is_reported_as_a_signal_not_a_code() {
        let facts = exit_facts(&portable_pty::ExitStatus::with_signal("Killed"));
        assert_eq!(facts.signal.as_deref(), Some("Killed"));
        assert_eq!(
            facts.exit_code, None,
            "the crate's synthetic 1 must not be reported as an exit code"
        );
    }

    /// A serial or SSH session has no child, so its end facts are the default.
    #[test]
    fn the_default_has_neither_an_exit_code_nor_a_signal() {
        let facts = EndFacts::default();
        assert_eq!(facts.exit_code, None);
        assert_eq!(facts.signal, None);
    }

    /// EOF on the pty master can be observed before the child is reapable: the shell closes its
    /// handle just before it exits. The reader takes one `try_wait` at that point; when it is too
    /// early the status is lost for ever, because no later path writes `Output::end`. This drives
    /// the real reader with a child whose status appears on the poll just after EOF — the window
    /// that made `panel_terminal_read_exposes_a_real_temporary_pty_exit` see `alive: false` with a
    /// null exit code in CI.
    #[test]
    fn an_exit_observed_just_after_eof_still_reaches_the_view() {
        #[derive(Debug)]
        struct StatusAfterEof {
            polls: Arc<std::sync::atomic::AtomicUsize>,
        }

        impl portable_pty::ChildKiller for StatusAfterEof {
            fn kill(&mut self) -> io::Result<()> {
                Ok(())
            }
            fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
                Box::new(StatusAfterEof {
                    polls: Arc::clone(&self.polls),
                })
            }
        }

        impl Child for StatusAfterEof {
            fn try_wait(&mut self) -> io::Result<Option<portable_pty::ExitStatus>> {
                if self.polls.fetch_add(1, Ordering::SeqCst) == 0 {
                    Ok(None) // the poll at EOF, before the child is reapable
                } else {
                    Ok(Some(portable_pty::ExitStatus::with_exit_code(7)))
                }
            }
            fn wait(&mut self) -> io::Result<portable_pty::ExitStatus> {
                Ok(portable_pty::ExitStatus::with_exit_code(7))
            }
            fn process_id(&self) -> Option<u32> {
                None
            }
            #[cfg(windows)]
            fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
                None
            }
        }

        struct ImmediateEof;
        impl Read for ImmediateEof {
            fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
                Ok(0)
            }
        }

        let output = Arc::new(Mutex::new(Output {
            ring: Ring::new(BUFFER_BYTES),
            notify: Arc::new(tokio::sync::Notify::new()),
            eof: false,
            closed: false,
            end: EndFacts::default(),
        }));
        let polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let child: Arc<Mutex<Box<dyn Child + Send + Sync>>> =
            Arc::new(Mutex::new(Box::new(StatusAfterEof {
                polls: Arc::clone(&polls),
            })));
        drain_reader(Box::new(ImmediateEof), Arc::clone(&output), child, None);

        let (answer, _) = read_output(&output, 0, None).expect("the ended session reads");
        assert!(!answer.alive, "the reader saw EOF");
        assert_eq!(
            answer.end.exit_code,
            Some(7),
            "a status that arrives just after EOF must reach the view"
        );
    }
}
