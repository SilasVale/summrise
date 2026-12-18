//! Stable, named refusals for the migration and anchor tooling.
//!
//! Every refusal carries a short machine-readable `code` (asserted by the tests and printed by
//! the CLI) and a human-readable `detail`. No refusal carries a private key, a bearer secret or a
//! raw token hash unless the operator supplied that hash as input for accounting.

use std::fmt;

/// One migration refusal: a stable code and an operator-facing sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationError {
    /// The stable, closed refusal code (snake_case).
    pub code: &'static str,
    /// What was refused and, where possible, what the operator should do instead.
    pub detail: String,
}

impl MigrationError {
    /// Build one refusal.
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for MigrationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for MigrationError {}

/// Result alias for the migration module.
pub type Result<T> = std::result::Result<T, MigrationError>;

/// Build an `Err` with a static code and a formatted detail.
pub(crate) fn err<T>(code: &'static str, detail: impl Into<String>) -> Result<T> {
    Err(MigrationError::new(code, detail))
}

/// Build a refusal value for places that produce an error rather than `Err(...)` (chiefly
/// `map_err` closures).
pub(crate) fn fail(code: &'static str, detail: impl Into<String>) -> MigrationError {
    MigrationError::new(code, detail)
}
