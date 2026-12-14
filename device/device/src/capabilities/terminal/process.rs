//! The terminal capability's process plumbing: the reader thread, exit facts, the write
//! gate and chunking, and the child/session teardown helpers.
//!
//! Split out of `capabilities::terminal` as a pure move; the parent imports the helpers its
//! registry code calls.

use super::*;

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

/// Close the session a child led, when the platform has a way to reach its descendants.
///
/// Windows terminates the direct child only; the ConPTY console's teardown is the platform's job.
/// The shell in a Unix child is a session leader (portable-pty calls `setsid()`), so this is where
/// the `sleep 30 &` case is handled.
#[cfg(unix)]
pub(super) fn close_session(pid: Option<u32>) {
    if let Some(pid) = pid {
        kill_session(pid);
    }
}

/// Windows: closing the session is the direct child's kill, which `Session::drop` already does.
#[cfg(not(unix))]
pub(super) fn close_session(_pid: Option<u32>) {}

/// Kill every process in the PTY child's session on Unix.
///
/// portable-pty starts the child with `setsid()`. That makes the child a session leader, and its
/// descendants inherit the session id even when the shell's job control puts a background job in a
/// new process group (the `sleep 30 &` case): `killpg(child)` kills the shell but not that job.
/// Linux exposes session membership through `/proc/<pid>/stat`, so members are signalled
/// individually; on other Unix only the process group can be reached, and a background group (or a
/// descendant that called `setsid` itself) can outlive the close.
#[cfg(unix)]
fn kill_session(session: u32) {
    // pid 0 means "this process group" to kill(2); pid 1 is init. Neither is a session we started.
    if session <= 1 {
        return;
    }

    let leader = Pid::from_raw(session as i32);
    let _ = killpg(leader, Signal::SIGKILL);

    #[cfg(target_os = "linux")]
    for pid in session_members(session) {
        // The scan can see this process if a test's own session id somehow matches; never signal it.
        if pid != std::process::id() {
            let _ = kill(Pid::from_raw(pid as i32), Signal::SIGKILL);
        }
    }

    // The group kill already covers the shell; this covers a backend that does not call `setsid`
    // (then the leader is still the process to signal) and the non-Linux case.
    let _ = kill(leader, Signal::SIGKILL);
}

/// The pids in `session` according to `/proc/<pid>/stat` (Linux only).
#[cfg(target_os = "linux")]
fn session_members(session: u32) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut members = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        // `pid (comm) state ppid pgrp session ...`; comm may contain spaces, so everything before its
        // closing parenthesis is skipped. A comm containing `) ` can still confuse the split — that is
        // the kernel's own ambiguous format — but the session id must still match, so the only
        // possible failure is a missed member, never a signal to a process from another session.
        let Some((_, fields)) = stat.rsplit_once(')') else {
            continue;
        };
        let mut fields = fields.split_whitespace();
        let _state = fields.next();
        let _ppid = fields.next();
        let _pgrp = fields.next();
        let Some(sid) = fields.next().and_then(|field| field.parse::<u32>().ok()) else {
            continue;
        };
        if sid == session {
            members.push(pid);
        }
    }
    members
}

/// A typed refusal for an id the caller sent.
pub(super) fn unknown(id: &SessionId) -> PtyError {
    PtyError::UnknownSession {
        id: id.as_str().to_owned(),
    }
}

/// Reject a terminal size outside `1..=MAX_DIMENSION`.
pub(super) fn validate_size(rows: u16, cols: u16) -> Result<(), PtyError> {
    if rows == 0 || cols == 0 || rows > MAX_DIMENSION || cols > MAX_DIMENSION {
        return Err(PtyError::InvalidSize {
            rows,
            cols,
            max: MAX_DIMENSION,
        });
    }
    Ok(())
}

/// The end facts are a pure function of the crate's `ExitStatus`, so their cases run everywhere.
///
/// The pty tests above reach the same parser through a real child, which only a Unix host can start.
/// The constructors used here exist on every target, so this module proves the exit-code versus
/// signal split on Windows CI; `windows_tests` below additionally starts a real console there.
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
