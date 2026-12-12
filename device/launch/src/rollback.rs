//! Pointer rollback and the consecutive-failure start watch.
//!
//! Extracted from `lib.rs` (seventh split cut): a version that fails to start
//! [`ROLLBACK_AFTER_FAILED_STARTS`] times in a row gets `current.txt` moved back to what
//! `previous.txt` named ([`roll_back_pointer`]), and [`StartWatch`] counts those failures. Every
//! public item is re-exported from the crate root, so public paths are unchanged.

use std::path::Path;

use crate::{
    current_pointer, inspect_version, previous_pointer, read_current_pointer,
    read_previous_pointer, remove_pointer, write_current_pointer, Pointer,
    ROLLBACK_AFTER_FAILED_STARTS,
};

/// The pointer move a rollback performed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PointerRollback {
    /// What `current.txt` named before the rollback, when it named anything.
    pub from: Option<String>,
    /// The version directory the pointer now names.
    pub to: String,
}

/// Write `current.txt` back to the version `previous.txt` recorded.
///
/// The rollback is verified before it is written: a previous pointer that names a missing or
/// inconsistent directory is refused, so a bad rollback cannot replace a bad current. On success
/// `previous.txt` is consumed, so the next failure has no target and cannot bounce between two
/// versions forever.
pub fn roll_back_pointer(install: &Path) -> Result<Option<PointerRollback>, String> {
    let previous = match read_previous_pointer(install) {
        Pointer::Version(name) => name,
        Pointer::Missing => return Ok(None),
        Pointer::Invalid(reason) => {
            return Err(format!(
                "{} is unusable: {reason}",
                previous_pointer(install).display()
            ));
        }
    };
    let current = match read_current_pointer(install) {
        Pointer::Version(name) => Some(name),
        Pointer::Missing | Pointer::Invalid(_) => None,
    };
    if current.as_deref() == Some(previous.as_str()) {
        // A crash after the rollback's pointer write but before its cleanup. Nothing to move.
        remove_pointer(&previous_pointer(install)).map_err(|error| {
            format!(
                "cannot remove the consumed {}: {error}",
                previous_pointer(install).display()
            )
        })?;
        return Ok(None);
    }
    inspect_version(install, &previous)
        .map_err(|error| format!("cannot roll back to version {previous:?}: {error}"))?;
    write_current_pointer(install, &previous).map_err(|error| {
        format!(
            "cannot roll back to version {previous:?}: writing {} failed: {error}",
            current_pointer(install).display()
        )
    })?;
    remove_pointer(&previous_pointer(install)).map_err(|error| {
        format!(
            "the rollback is in place, but {} cannot be removed: {error}",
            previous_pointer(install).display()
        )
    })?;
    Ok(Some(PointerRollback {
        from: current,
        to: previous,
    }))
}

/// Counts consecutive failed starts of the version `current.txt` names.
///
/// The supervisor feeds it every start that failed (spawn error, or a child that died before it was
/// stable) and every child that stayed up ([`StartWatch::on_stable`] resets). At
/// [`ROLLBACK_AFTER_FAILED_STARTS`] it performs the pointer rollback and resets, so the previous
/// version gets a fresh restart budget instead of inheriting the failed one's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartWatch {
    failed_starts: u8,
}

impl StartWatch {
    /// A watch with no failures yet.
    pub fn new() -> StartWatch {
        StartWatch::default()
    }

    /// How many consecutive failed starts have been recorded.
    pub fn failed_starts(&self) -> u8 {
        self.failed_starts
    }

    /// A child stayed up long enough to count as a successful start.
    pub fn on_stable(&mut self) {
        self.failed_starts = 0;
    }

    /// Record one failed start, and roll the pointer back when the rule says so.
    ///
    /// A pre-versioned install has no pointer to write, so failures there stay with the existing
    /// restart budget.
    pub fn on_failed_start(&mut self, install: &Path) -> Result<Option<PointerRollback>, String> {
        if matches!(read_current_pointer(install), Pointer::Missing) {
            return Ok(None);
        }
        self.failed_starts = self.failed_starts.saturating_add(1);
        if self.failed_starts < ROLLBACK_AFTER_FAILED_STARTS {
            return Ok(None);
        }
        self.failed_starts = 0;
        roll_back_pointer(install)
    }
}
