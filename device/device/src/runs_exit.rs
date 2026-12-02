//! Pure exit-disposition vocabulary for accepted runs.
//!
//! This module names how a run's record may end — finished, interrupted, or without a worker —
//! and supplies honest fixed sentences for the two non-success endings. It deliberately owns no
//! I/O, no clock and no shared state: it never reads a path, never observes time, never launches a
//! child and never logs. Later tasks consume this vocabulary at the durable close seam; until then
//! these items are used only by tests, so the allowance below is necessary.
#![allow(dead_code)]

use crate::runs_live::RunState;

/// The closed set of ways a run's durable record may end.
///
/// There are exactly three spellings and no others: a confirmed finish, an unconfirmed or still
/// live ending, and a refusal to start. Nothing here carries an exit code, an id, a path or any
/// request fact, so this value can never invent a success.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExitDisposition {
    Finished,
    Interrupted,
    WorkerUnavailable,
}

impl ExitDisposition {
    /// The one closed spelling written to a durable close line.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ExitDisposition::Finished => "finished",
            ExitDisposition::Interrupted => "interrupted",
            ExitDisposition::WorkerUnavailable => "worker_unavailable",
        }
    }
}

/// Honest wording for a run that ended without an observed result: it was interrupted, its result
/// is not recorded, and no exit code was observed. This never claims success.
pub(crate) fn interrupted_sentence() -> &'static str {
    "the run was interrupted and its result is not recorded; no exit code was observed"
}

/// Honest wording for a refusal before a command could start: no worker could be created, so the
/// command was not started. This never claims success or an exit code.
pub(crate) fn worker_unavailable_sentence() -> &'static str {
    "the worker could not be created so the command was not started"
}

/// Map the executor-confirmed state to its honest disposition.
///
/// Only a confirmed terminal state is `Finished`. `Unknown`, `Accepted` and `Running` are all
/// `Interrupted`: none has an observed result, so none may be reported as a finish. This function
/// is pure — it reads no state beyond the value it is given and records nothing.
pub(crate) fn disposition_of(state: RunState) -> ExitDisposition {
    match state {
        RunState::Succeeded(_)
        | RunState::Failed(_)
        | RunState::TimedOut
        | RunState::Signalled
        | RunState::Cancelled => ExitDisposition::Finished,
        RunState::Accepted | RunState::Running | RunState::Unknown => ExitDisposition::Interrupted,
    }
}

#[cfg(test)]
mod tests {
    use crate::runs_live::RunState;

    use super::{
        disposition_of, interrupted_sentence, worker_unavailable_sentence, ExitDisposition,
    };

    #[test]
    fn an_interrupted_disposition_never_claims_success() {
        // An unconfirmed state and a still-live state are not a finish: both must be interrupted.
        assert_eq!(
            disposition_of(RunState::Unknown),
            ExitDisposition::Interrupted,
            "unknown is not a terminal success"
        );
        assert_eq!(
            disposition_of(RunState::Running),
            ExitDisposition::Interrupted,
            "a running run has no observed result"
        );

        // Only a confirmed terminal state is finished.
        assert_eq!(
            disposition_of(RunState::Succeeded(0)),
            ExitDisposition::Finished,
            "a confirmed terminal state is the only finished disposition"
        );

        // Neither honest ending may borrow success wording or an exit code.
        let banned = ["success", "succeeded", "exit 0", "completed"];
        for sentence in [interrupted_sentence(), worker_unavailable_sentence()] {
            let lower = sentence.to_lowercase();
            for word in banned {
                assert!(
                    !lower.contains(word),
                    "sentence {sentence:?} must not contain {word:?}"
                );
            }
        }
    }

    #[test]
    fn every_disposition_has_one_closed_spelling() {
        assert_eq!(ExitDisposition::Finished.as_str(), "finished");
        assert_eq!(ExitDisposition::Interrupted.as_str(), "interrupted");
        assert_eq!(
            ExitDisposition::WorkerUnavailable.as_str(),
            "worker_unavailable"
        );

        let spellings = [
            ExitDisposition::Finished.as_str(),
            ExitDisposition::Interrupted.as_str(),
            ExitDisposition::WorkerUnavailable.as_str(),
        ];
        for (i, left) in spellings.iter().enumerate() {
            for right in spellings.iter().skip(i + 1) {
                assert_ne!(left, right, "each disposition has its own spelling");
            }
        }
    }

    #[test]
    fn the_disposition_module_stays_pure() {
        let source = include_str!("runs_exit.rs");
        // Build each forbidden token at run time so this guard never plants the token it forbids.
        let forbidden = [
            ["std", "::", "fs"].concat(),
            ["std", "::", "time"].concat(),
            ["std", "::", "process"].concat(),
            ["Once", "Lock"].concat(),
            ["eprintln", "!"].concat(),
            ["ser", "de"].concat(),
        ];
        for token in &forbidden {
            assert!(
                !source.contains(token.as_str()),
                "the pure disposition module must not contain {token}"
            );
        }
    }
}
