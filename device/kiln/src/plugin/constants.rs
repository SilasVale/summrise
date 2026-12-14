//! The plugin-wide bounds: the protocol output limit, the broker timeout and the result limit.

/// Protocol-level output limit; also rechecked when reading the CLI response.
pub(super) const MAX_OUTPUT_BYTES: usize = 64 * 1024;
pub(super) const TIMEOUT_MS: u64 = 10_000;
pub(super) const MAX_RESULT_BYTES: usize = 64 * 1024;
