//! The SSH profile vocabulary of failures: the command class a host decided, and the
//! field-naming error type.
//!
//! Split from `ssh_profiles.rs` (fifth cut). `super::*` brings the parent imports.

use super::*;

/// The command class the host decided from the actual argv, not the plugin's claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SshCommandClass {
    ReadOnly,
    Destructive,
}

/// A safe profile/contract error. It names a field, never its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SshProfileError {
    pub field: &'static str,
}

impl SshProfileError {
    pub(crate) fn invalid(field: &'static str) -> Self {
        Self { field }
    }
}

impl fmt::Display for SshProfileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "the SSH profile {} is invalid", self.field)
    }
}

impl std::error::Error for SshProfileError {}
