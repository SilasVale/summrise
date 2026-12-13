//! The backend-specific half of a terminal session: what one kind of session runs, and the
//! shared write and teardown paths over it.
//!
//! Split out of `capabilities::terminal` as a pure move. The items keep the reach they had in the
//! parent through `pub(super)`, so the parent and the sibling submodules' `super::*` globs keep
//! resolving them.

use super::*;

/// One live session.
pub(super) struct Session {
    pub(super) id: SessionId,
    pub(super) kind: Kind,
    /// The door that opened the session.
    pub(super) holder: Holder,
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
