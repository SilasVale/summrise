//! The runs capability (design §4.5): run a command once, capture its output, keep a short history.
//!
//! A run is one process, not a session: it is spawned, its two output streams are drained, and it is
//! reaped before the tool returns. The default form is an argv array — `command` plus `args` — spawned
//! **without a shell**, so a `$`, a `*` or a `;` is an ordinary character and nothing is interpolated.
//! `shell: true` is the explicit exception: the whole `command` string is handed to the platform shell
//! (`sh -c` on Unix, `cmd /C` on Windows), and then the shell, not this capability, parses it. `args`
//! belongs to the argv form and may not be combined with `shell: true`; a shell line that needs
//! arguments puts them in its `command` string.
//!
//! **The working directory is sandboxed; the command is not.** `cwd` is resolved through the same
//! files-root check `files` uses (an absolute path, a `..` component or a symlink that leaves the root
//! is refused before anything is spawned), and it defaults to the files root. That check decides
//! where the process starts. Once it is running it is an ordinary process of the device's user with
//! whatever access that user has: this is not a jail, and `runs.exec` is a destructive tool because
//! the code it runs is arbitrary.
//!
//! Output is bounded: [`MAX_STDOUT_BYTES`] and [`MAX_STDERR_BYTES`] are retained as the **head** of
//! each stream. `truncated` means data may be omitted due to a cap or capture without known clean EOF.
//! Both pipes are drained concurrently even after their cap is reached, so a command that writes more
//! than the cap finishes instead of blocking on a full pipe. History counts are bytes observed before
//! each stream's handoff and can be lower bounds; history has no completeness field.
//! `env` carries at most [`MAX_ENV_VARS`] variables with values of
//! at most [`MAX_ENV_VALUE_BYTES`] bytes, added to the device's own environment. `timeout_ms` defaults
//! to [`DEFAULT_TIMEOUT_MS`] and may not
//! exceed [`MAX_TIMEOUT_MS`]; on expiry the child's **process group** is killed on Unix (the same
//! lesson the PTY capability learned) and its **Job Object** on Windows, the child is reaped, and
//! the result is `exit_code: null` with `timed_out: true`.
//!
//! History is one JSON line per run in `<data>/runs.jsonl`, with the output bodies deliberately left
//! out: a row is `{id, command, args, cwd, exit_code, timed_out, duration_ms, started_at_ms,
//! stdout_bytes, stderr_bytes, stdout_preview, stderr_preview}`. The previews are the first
//! [`PREVIEW_CHARS`] characters of each stream with common credential shapes replaced by `***`; the
//! file holds at most [`HISTORY_LINES`] rows, and the next run rotates
//! it to `<data>/runs.1.jsonl` first, so the newest rows are always in the current file. `list` and
//! `get` read the current file and then the rotated one, newest first.
//!
//! Stdout and stderr are decoded into UTF-8 text once, by [`crate::runs_live::text`]: ASCII and valid
//! UTF-8 pass through, and invalid UTF-8 is decoded with the active Windows console output code
//! page (the system ANSI code page when no console is attached, the OEM page as fallback) instead
//! of turning a PowerShell message or a Chinese path into U+FFFD. The recorded result, the
//! history previews and every live reader share that one decoding. While a run is still executing,
//! each capture thread publishes its decoded text to the live-run store, so `runs.status` and the
//! desktop Run window follow the latest output tail before the call answers; the history byte
//! counts (`stdout_bytes`, `stderr_bytes`) remain the raw observed stream lengths.
//!
//! A history that cannot be written is not a failed run. The command already ran and its result is
//! returned with `history_recorded: false`; the failure is appended to `<data>/events.jsonl` as a
//! `runs_history_failed` event carrying the io error. Errors before the spawn — validation,
//! a cwd outside the sandbox, or the spawn itself — return no result. Completed nonzero or timed-out
//! runs fail the tool call while retaining their bounded capture in the tool error.

#[cfg(test)]
use std::collections::BTreeMap;
#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::io::{self, Read, Write};
#[cfg(test)]
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::{Arc, Mutex};
#[cfg(test)]
use std::thread;
#[cfg(test)]
use std::time::{Duration, Instant};

#[cfg(test)]
use crate::capabilities::files;
#[cfg(test)]
use crate::runs_exit::{disposition_of, ExitDisposition};
#[cfg(test)]
use crate::runs_live::RunState;
#[cfg(test)]
use crate::runs_pending::PendingFact;
mod types;

pub(crate) use types::ExecOutcome;
pub use types::{ExecRequest, Limits, Record};
mod preview;

use preview::preview_of;
mod error;

pub use error::RunsError;
mod worker;

#[cfg(test)]
use worker::{RegisterError, WorkerRegistry};

mod executor;

#[cfg(test)]
use executor::AcceptDecision;
pub use executor::Runs;

mod history;

mod lifecycle;

mod workers;

mod exec;

mod process;

mod capture;

use history::{elapsed_ms, lock, now_ms, record_event};

use capture::{join_capture, spawn_capture, CaptureTask, LiveSink};

use process::{kill_and_reap, platform_shell, spawn_in_tree};

/// How many bytes of a command's standard output are retained.
pub const MAX_STDOUT_BYTES: usize = 1024 * 1024;

/// How many bytes of a command's standard error are retained.
pub const MAX_STDERR_BYTES: usize = 1024 * 1024;

/// The declaration's caps: the schema and this implementation read the same numbers.
pub use summrise_core::capabilities::runs::{
    DEFAULT_LIST_LIMIT, DEFAULT_TIMEOUT_MS, MAX_LIST_LIMIT, MAX_TIMEOUT_MS,
};

/// The most environment variables one run may set.
pub const MAX_ENV_VARS: usize = 32;

/// The most bytes one environment value may carry.
pub const MAX_ENV_VALUE_BYTES: usize = 4096;

/// How many history rows the current file holds before it is rotated.
/// The most bytes a command line and its arguments may carry together.
///
/// The history stores the command as it was given, so an unbounded one makes an unbounded row; 8 KiB is
/// several times the longest real command line and far below anything that would turn a listing into a
/// memory event.
pub const MAX_COMMAND_BYTES: usize = 8 * 1024;

pub const HISTORY_LINES: usize = 10_000;

/// The most bytes one history read loads: the newest rows, not the whole file.
///
/// Ten thousand rows of a few hundred bytes each is a few megabytes; a file of rows with long environments
/// or big outputs would otherwise be read whole before every `list`, `get` and `append`.
pub const HISTORY_READ_BYTES: u64 = 8 * 1024 * 1024;

/// The history file under `<data>`.
pub const HISTORY_FILE: &str = "runs.jsonl";

/// The rotated history file under `<data>`.
pub const ROTATED_HISTORY_FILE: &str = "runs.1.jsonl";

/// How many characters of each stream the history keeps. Small on purpose: the history is a record
/// of what ran, not a log store, and every row is read back by a page.
pub const PREVIEW_CHARS: usize = 2_048;

/// How often the parent checks whether the child has exited.
const POLL_INTERVAL_MS: u64 = 10;

/// The most `wait: false` workers one registry may hold at once. A slot is reserved before its
/// thread exists and ended workers are reaped on reservation, so this bounds *live* threads, not
/// the total number of runs a device can accept.
const MAX_WORKERS: usize = 64;

/// How often a shutdown drain checks whether a worker has finished. The whole drain is bounded by
/// the caller's deadline, so this only controls how promptly that bound is noticed.
const DRAIN_POLL_INTERVAL_MS: u64 = 10;

/// What a bounded shutdown drain observed. Counts only; no id, pid or path is reported.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DrainSummary {
    /// Workers that had already ended and were joined.
    pub joined: usize,
    /// Still-live runs whose group was killed and whose row was closed `interrupted`.
    pub interrupted: usize,
}

/// Reject a request before anything is spawned.
fn validate(request: &ExecRequest, limits: &Limits) -> Result<(), RunsError> {
    if request.command.is_empty() {
        return Err(RunsError::EmptyCommand);
    }
    if request.shell && !request.args.is_empty() {
        return Err(RunsError::ShellTakesNoArgs);
    }
    if let Some(timeout_ms) = request.timeout_ms {
        if timeout_ms == 0 || timeout_ms > limits.max_timeout_ms {
            return Err(RunsError::InvalidTimeout {
                timeout_ms,
                max: limits.max_timeout_ms,
            });
        }
    }
    let command_bytes: usize = request.command.len()
        + request
            .args
            .iter()
            .map(|argument| argument.len() + 1)
            .sum::<usize>();
    if command_bytes > limits.max_command_bytes {
        return Err(RunsError::CommandTooLarge {
            len: command_bytes,
            max: limits.max_command_bytes,
        });
    }
    if request.env.len() > limits.max_env_vars {
        return Err(RunsError::TooManyEnv {
            count: request.env.len(),
            max: limits.max_env_vars,
        });
    }
    for (name, value) in &request.env {
        if name.is_empty() || name.contains('=') || name.contains('\0') || value.contains('\0') {
            return Err(RunsError::InvalidEnv);
        }
        if value.len() > limits.max_env_value_bytes {
            return Err(RunsError::EnvValueTooLarge {
                len: value.len(),
                max: limits.max_env_value_bytes,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

mod tools;

#[cfg(test)]
pub use tools::call;
#[cfg(test)]
pub use tools::names;
pub use tools::{call_for_ctx, owns};

#[cfg(all(test, unix))]
pub(crate) mod open_pipe_fixture {
    use std::process::{Child, Command};

    use super::*;
    use crate::test_support::{process_is_dead, TempDir};
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::mpsc;

    // Payloads stay in the environment, so command/argv history cannot contain the markers.
    // The paused holder stays stopped durably: a stopped member of a process group whose leader
    // exits is sent SIGHUP (then SIGCONT) because the group is orphaned, so the holder ignores
    // HUP and stops itself again instead of dying before the test can observe the state.
    const SCRIPT: &str = r#"
printf '%s\n' "$$" > "$PIPE_PARENT" || { printf 'no-holder\n' > "$PIPE_REGISTRATION_FAILED"; exit 125; }
sh -c 'if [ "${PIPE_PAUSE_REGISTRATION:-}" = 1 ]; then trap "" HUP; while :; do kill -STOP "$$"; done; fi; printf ready > "$PIPE_READY"; IFS= read -r release < "$PIPE_CONTROL"; printf "%s" "$PIPE_LATE_OUT"; printf "%s" "$PIPE_LATE_ERR" >&2' &
holder=$!
if [ -n "${PIPE_RESCUE_PID:-}" ]; then
    printf '%s %s\n' "$$" "$holder" > "$PIPE_RESCUE_PID" || { kill -KILL "$holder"; wait "$holder"; printf 'holder-reaped\n' > "$PIPE_REGISTRATION_FAILED"; exit 125; }
fi
if ! printf '%s\n' "$holder" > "$PIPE_HOLDER" || ! IFS= read -r registered < "$PIPE_HOLDER" || [ "$registered" != "$holder" ]; then
    kill -KILL "$holder" 2>/dev/null
    wait "$holder" 2>/dev/null
    printf 'holder-reaped\n' > "$PIPE_REGISTRATION_FAILED"
    exit 125
fi
printf '%s' "$PIPE_OUT"
printf '%s' "$PIPE_ERR" >&2
exit "$PIPE_EXIT"
"#;

    /// Owns only this fixture's private FIFO, PID files and worker. Installed before any spawn.
    pub(crate) struct OpenPipe<T> {
        _dir: TempDir,
        parent: PathBuf,
        holder: PathBuf,
        registration_failed: PathBuf,
        ready: PathBuf,
        control: Option<fs::File>,
        setup_child: Option<Child>,
        worker: Option<thread::JoinHandle<()>>,
        receiver: mpsc::Receiver<T>,
        started: Instant,
        pub(crate) request: ExecRequest,
    }

    impl<T: Send + 'static> OpenPipe<T> {
        pub(crate) fn start(
            label: &str,
            stdout: &str,
            stderr: &str,
            exit: i32,
            run: impl FnOnce(ExecRequest) -> T + Send + 'static,
        ) -> Self {
            let dir = TempDir::new(label);
            let fifo = dir.join("release.fifo");
            let (sender, receiver) = mpsc::channel();
            let mut owned = Self {
                parent: dir.join("parent.pid"),
                holder: dir.join("holder.pid"),
                registration_failed: dir.join("registration.failed"),
                ready: dir.join("ready"),
                _dir: dir,
                control: None,
                setup_child: None,
                worker: None,
                receiver,
                started: Instant::now(),
                request: ExecRequest::default(),
            };
            owned.setup_child = Some(
                Command::new("mkfifo")
                    .arg(&fifo)
                    .spawn()
                    .expect("SETUP: mkfifo exists"),
            );
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if let Some(status) = owned
                    .setup_child
                    .as_mut()
                    .unwrap()
                    .try_wait()
                    .expect("SETUP: wait mkfifo")
                {
                    assert!(status.success(), "SETUP: mkfifo failed: {status}");
                    owned.setup_child.take(); // try_wait reaped the direct child.
                    break;
                }
                assert!(Instant::now() < deadline, "SETUP: mkfifo deadline");
                thread::sleep(Duration::from_millis(10));
            }
            // O_RDWR avoids a blocking open, including teardown before the holder reaches read.
            owned.control = Some(
                fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .custom_flags(nix::libc::O_NONBLOCK)
                    .open(&fifo)
                    .expect("SETUP: open private FIFO"),
            );
            owned.request = ExecRequest {
                command: "sh".to_owned(),
                args: vec!["-c".to_owned(), SCRIPT.to_owned()],
                timeout_ms: Some(30_000),
                env: BTreeMap::from([
                    (
                        "PIPE_PARENT".to_owned(),
                        owned.parent.to_string_lossy().into_owned(),
                    ),
                    (
                        "PIPE_HOLDER".to_owned(),
                        owned.holder.to_string_lossy().into_owned(),
                    ),
                    (
                        "PIPE_REGISTRATION_FAILED".to_owned(),
                        owned.registration_failed.to_string_lossy().into_owned(),
                    ),
                    (
                        "PIPE_READY".to_owned(),
                        owned.ready.to_string_lossy().into_owned(),
                    ),
                    (
                        "PIPE_CONTROL".to_owned(),
                        fifo.to_string_lossy().into_owned(),
                    ),
                    ("PIPE_PAUSE_REGISTRATION".to_owned(), String::new()),
                    ("PIPE_RESCUE_PID".to_owned(), String::new()),
                    ("PIPE_OUT".to_owned(), stdout.to_owned()),
                    ("PIPE_ERR".to_owned(), stderr.to_owned()),
                    ("PIPE_EXIT".to_owned(), exit.to_string()),
                    ("PIPE_LATE_OUT".to_owned(), "late-owned-stdout".to_owned()),
                    ("PIPE_LATE_ERR".to_owned(), "late-owned-stderr".to_owned()),
                ]),
                ..ExecRequest::default()
            };
            let request = owned.request.clone();
            owned.worker = Some(thread::spawn(move || {
                let _ = sender.send(run(request));
            }));
            owned
        }

        pub(crate) fn wait_ready(&self) -> Result<u32, String> {
            let deadline = self.started + Duration::from_secs(5);
            loop {
                if self.registration_failed.exists() {
                    return Err("SETUP: parent could not publish holder registration".to_owned());
                }
                if self.ready.exists() {
                    if let Some(pid) = self.holder_pid() {
                        if !process_is_dead(pid) {
                            return Ok(pid);
                        }
                        return Err("SETUP: holder stopped before result".to_owned());
                    }
                    // The holder can signal readiness before its parent publishes $!.
                }
                if Instant::now() >= deadline {
                    return Err("SETUP: holder readiness deadline".to_owned());
                }
                thread::sleep(Duration::from_millis(10));
            }
        }

        pub(crate) fn receive(&self) -> Result<T, String> {
            let remaining =
                (self.started + Duration::from_secs(15)).saturating_duration_since(Instant::now());
            self.receiver
                .recv_timeout(remaining)
                .map_err(|error| format!("WATCHDOG: {error}"))
        }

        pub(crate) fn holder_pid(&self) -> Option<u32> {
            read_pid(&self.holder)
        }
        pub(crate) fn elapsed(&self) -> Duration {
            self.started.elapsed()
        }
    }

    fn read_pid(path: &Path) -> Option<u32> {
        fs::read_to_string(path)
            .ok()?
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|pid| *pid > 1)
    }

    impl<T> OpenPipe<T> {
        pub(crate) fn cleanup(&mut self) -> Result<(), String> {
            if let Some(control) = self.control.as_mut() {
                let _ = control.write_all(b"release\n");
            }
            if let Some(mut child) = self.setup_child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            let graceful = Instant::now() + Duration::from_secs(3);
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let parent = read_pid(&self.parent);
                let holder = read_pid(&self.holder);
                let finished = self
                    .worker
                    .as_ref()
                    .is_none_or(|worker| worker.is_finished());
                // An absent expected PID is unknown, never evidence that an actor stopped.
                // A parent receipt is written only before any fork or after kill + wait.
                let failure = fs::read_to_string(&self.registration_failed).unwrap_or_default();
                let never_started = self.worker.is_none() && parent.is_none() && holder.is_none();
                let no_holder = parent.is_none() && holder.is_none() && failure == "no-holder\n";
                let holder_stopped = holder
                    .map(process_is_dead)
                    .unwrap_or(failure == "holder-reaped\n");
                let stopped = never_started
                    || no_holder
                    || (parent.is_some_and(process_is_dead) && holder_stopped);
                if stopped && finished {
                    self.control.take();
                    if let Some(worker) = self.worker.take() {
                        worker
                            .join()
                            .map_err(|_| "fixture worker panicked".to_owned())?;
                        eprintln!("owned pipe cleanup: parent={parent:?} holder={holder:?} stopped=true worker_joined=true elapsed={:?}", self.started.elapsed());
                    }
                    return Ok(());
                }
                if Instant::now() >= graceful {
                    // Signal only the private recorded group after an owned member confirms it.
                    if let Some(group) = parent {
                        for pid in parent
                            .into_iter()
                            .chain(holder)
                            .filter(|pid| !process_is_dead(*pid))
                        {
                            use nix::sys::signal::{killpg, Signal};
                            use nix::unistd::{getpgid, Pid};
                            if getpgid(Some(Pid::from_raw(pid as i32))).ok()
                                == Some(Pid::from_raw(group as i32))
                            {
                                let _ = killpg(Pid::from_raw(group as i32), Signal::SIGKILL);
                                break;
                            }
                        }
                    }
                }
                if Instant::now() >= deadline {
                    return Err(format!("fixture cleanup deadline: parent={parent:?} holder={holder:?} stopped={stopped} worker_finished={finished}"));
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl<T> Drop for OpenPipe<T> {
        fn drop(&mut self) {
            if let Err(error) = self.cleanup() {
                eprintln!("{error}");
            }
        }
    }
}
