use super::*;

pub(super) const PATIENCE: Duration = Duration::from_secs(10);
pub(super) const DIRECT_TIMEOUT_MS: u64 = 2_000;
/// Long enough for a direct attempt to fail, short enough to keep the
/// fallback test fast.
pub(super) const FALLBACK_TIMEOUT_MS: u64 = 300;
/// The handshake deadline a served session uses in these tests. It is the
/// production-shaped value, not a tiny test one, because the point of the
/// stalled-connection test is that the real peer gets through well inside
/// the window a device would actually use.
pub(super) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
