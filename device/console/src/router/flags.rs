//! The env flags that gate the router and the signed peer route.
//!
//! [`ROUTER_FLAG`] gates the MCP door's call into [`super::route`] (on by default), and
//! [`ROUTE_GRANT_FLAG`] gates the peer door's signed `RouteGrant` answer (off by default). The pure
//! parses beside them are what the tests pin, without mutating the process env.

use std::ffi::OsStr;

use summrise_protocol::route::MAX_ROUTE_TTL_MS;

/// The flag that gates the MCP door's call into [`route`].
///
/// On is the default: only an explicit `0` keeps the door on its inline arm (D7).
pub const ROUTER_FLAG: &str = "SUMMRISE_P4_ROUTER";

/// Whether one flag value enables the router: anything but exactly `0`.
pub(super) fn router_enabled(value: Option<&OsStr>) -> bool {
    value != Some(OsStr::new("0"))
}

/// Whether this process should route through [`route`] (the default).
///
/// The pure parse beside it is what the tests pin, without mutating the process env.
pub fn enabled() -> bool {
    router_enabled(std::env::var_os(ROUTER_FLAG).as_deref())
}

/// The flag that gates the peer door's signed `RouteGrant` answer.
///
/// Off is the default: `/peer/resolve` answers exactly what it answered before - the resolution
/// and the device id. On, a resolved node call also carries a signed route naming the target's
/// broker candidates, so an entry node can dial instead of answering the typed `unavailable`.
pub const ROUTE_GRANT_FLAG: &str = "SUMMRISE_P5_ROUTE";

/// How long one peer route may live: a one-shot routing fact, not a seven-day grant.
pub const PEER_ROUTE_TTL_MS: u64 = 30_000;

/// A route lifetime is a route's: non-zero and at most the wire maximum.
const _: () = assert!(PEER_ROUTE_TTL_MS > 0 && PEER_ROUTE_TTL_MS <= MAX_ROUTE_TTL_MS);

/// Whether one flag value enables the signed route: exactly `1`, and nothing else.
pub(super) fn route_grant_enabled(value: Option<&OsStr>) -> bool {
    value == Some(OsStr::new("1"))
}

/// Whether this process's peer door answers a signed route.
///
/// The pure parse beside it is what the tests pin, without mutating the process env.
pub fn route_grant_on() -> bool {
    route_grant_enabled(std::env::var_os(ROUTE_GRANT_FLAG).as_deref())
}
