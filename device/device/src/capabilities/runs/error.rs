//! Why a run was refused or failed, and the sentence a caller reads for it.

use std::fmt;
use std::io;

use crate::capabilities::files;

/// Why a run was refused or failed.
#[derive(Debug)]
pub enum RunsError {
    /// `command` is empty.
    EmptyCommand,
    /// `shell: true` was combined with `args`; the shell form takes the whole command line in
    /// `command`, and there is no portable way to splice an argv array into a shell string.
    ShellTakesNoArgs,
    /// The timeout is zero or above [`Limits::max_timeout_ms`].
    InvalidTimeout {
        /// The value the caller named.
        timeout_ms: u64,
        /// The largest accepted value.
        max: u64,
    },
    /// The request named more environment variables than the cap.
    TooManyEnv {
        /// How many were named.
        count: usize,
        /// The cap.
        max: usize,
    },
    /// One environment value is longer than the cap.
    EnvValueTooLarge {
        /// Its length in bytes.
        len: usize,
        /// The cap.
        max: usize,
    },
    /// An environment name is empty or contains `=`, or a name or value contains NUL.
    InvalidEnv,
    /// The command and its arguments exceed the cap together.
    CommandTooLarge {
        /// Its length in bytes, arguments included.
        len: usize,
        /// The cap.
        max: usize,
    },
    /// The working directory did not resolve to a directory inside the files root.
    Cwd(files::FilesError),
    /// `command` named a program that does not exist, so the run never started.
    ///
    /// It is named apart from [`RunsError::Io`] because every platform reports this one differently
    /// ("No such file or directory", "The system cannot find the file specified"): the reason a
    /// caller reads must be the device's, not the operating system's.
    ProgramNotFound,
    /// The command could not be spawned or the history could not be read or written.
    Io(io::Error),
    /// `runs.get` named an id no history row carries, or a replay named a run whose live row is
    /// gone (evicted, or from a previous boot).
    UnknownRun,
    /// `runs.list` was asked for more rows than the cap.
    LimitTooLarge {
        /// The requested limit.
        limit: usize,
        /// The cap.
        max: usize,
    },
    /// A live key was reused with a different canonical request. Refused before any spawn.
    IdempotencyConflict,
    /// A key exceeded the executor's byte cap. Refused whole, before any spawn.
    InvalidIdempotencyKey,
    /// The pending acceptance row could not be written. No run was accepted and the child was
    /// killed and reaped; retry the call with no id, because none was ever confirmed.
    PendingUnavailable,
    /// No worker could be reserved for the run. Retry the call; no run was started.
    WorkerUnavailable,
    /// The call was cancelled (or its target deadline passed) before the command was spawned.
    /// Nothing ran and no run id exists.
    Cancelled,
    /// The private idempotency ledger could not be opened or written. Nothing was started.
    ///
    /// Named apart from [`RunsError::Io`] so a caller can tell a ledger failure from a history
    /// failure without parsing a sentence; the variant carries no data, so no path leaks. Kept
    /// beside the exit-durable refusals so every typed "not started" outcome is visible here.
    DedupeUnavailable,
}

impl fmt::Display for RunsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunsError::EmptyCommand => write!(f, "command must not be empty"),
            RunsError::ShellTakesNoArgs => write!(
                f,
                "shell: true takes the whole command line in command; args is the argv form"
            ),
            RunsError::InvalidTimeout { timeout_ms, max } => {
                write!(f, "timeout_ms is 1..={max}, not {timeout_ms}")
            }
            RunsError::TooManyEnv { count, max } => {
                write!(f, "env carries at most {max} variables, not {count}")
            }
            RunsError::EnvValueTooLarge { len, max } => {
                write!(f, "an environment value is {len} bytes; the cap is {max}")
            }
            RunsError::CommandTooLarge { len, max } => {
                write!(f, "the command line is {len} bytes with its arguments; the cap is {max}")
            }
            RunsError::InvalidEnv => write!(
                f,
                "an environment name must be non-empty and contain no '=' or NUL; a value contains no NUL"
            ),
            RunsError::Cwd(error) => write!(f, "the working directory: {error}"),
            RunsError::ProgramNotFound => write!(f, "program not found"),
            RunsError::Io(error) => write!(f, "{error}"),
            RunsError::UnknownRun => write!(f, "no run has that id"),
            RunsError::LimitTooLarge { limit, max } => {
                write!(f, "runs.list returns at most {max} rows, not {limit}")
            }
            RunsError::IdempotencyConflict => write!(
                f,
                "the idempotency key was already accepted for a different request"
            ),
            RunsError::InvalidIdempotencyKey => write!(f, "the idempotency key is too long"),
            RunsError::PendingUnavailable => write!(
                f,
                "the run was not accepted: the pending acceptance could not be recorded; retry the call — no run was started"
            ),
            RunsError::Cancelled => write!(
                f,
                "the call was cancelled before the command started; no run was created"
            ),
            RunsError::WorkerUnavailable => write!(
                f,
                "the run was not started: no worker is available; retry the call — no run was started"
            ),
            RunsError::DedupeUnavailable => write!(
                f,
                "the run idempotency ledger is unavailable; the command was not started"
            ),
        }
    }
}

impl std::error::Error for RunsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            RunsError::Cwd(error) => Some(error),
            RunsError::Io(error) => Some(error),
            _ => None,
        }
    }
}
