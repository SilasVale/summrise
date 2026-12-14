//! The pinned file's vocabulary: its name, the wrapper version and the operator rollback flag.

/// The file the pinned snapshot lives in, under the device's data directory.
pub(crate) const REVOCATIONS_FILE: &str = "peer-revocations.json";

/// The wrapper's own version. An unknown one is refused whole, like every other versioned shape.
pub(super) const STORE_VERSION: u8 = 1;

/// The documented rollback. `0` makes the device ignore revocation frames and lets an
/// unreadable pin open; a healthy verified pin still refuses its list. The file is kept.
const ROLLBACK_ENV: &str = "SUMMRISE_C2_REVOCATIONS";

/// Whether this build applies revocation frames: on unless the operator sets `0`.
pub(crate) fn enabled() -> bool {
    enabled_from(std::env::var(ROLLBACK_ENV).ok().as_deref())
}

/// The flag's value as one pure decision, so a test never mutates the process environment.
fn enabled_from(value: Option<&str>) -> bool {
    !matches!(value, Some("0"))
}

#[cfg(test)]
mod tests;
