//! The loopback route table in path form, for the entry door's disjointness test.
//!
//! Every path [`crate::http::router`] serves on the loopback listener is listed here, so the
//! public door's test can prove it never reaches one of them. Test-only: nothing at runtime reads
//! this list, and the router remains the single place a route is declared.

/// Every path the loopback router answers, for the disjointness test the entry door runs.
///
/// It is the route table above in path form: a path here is served by the loopback listener with
/// the device's own authority, and the public door must never reach one of them.
#[cfg(test)]
pub(crate) const LOOPBACK_ROUTES: &[&str] = &[
    "/",
    "/panel",
    "/activity",
    "/api/activity",
    "/journal/read",
    "/ops/frame",
    "/ops/frames",
    "/panel/enroll",
    "/api/panel/update",
    "/api/panel",
    "/api/panel/bootstrap",
    "/api/panel/bootstrap/redeem",
    "/api/panel/workspace",
    "/api/panel/ops",
    "/api/panel/files",
    "/api/panel/files/preview",
    "/api/panel/files/diff",
    "/api/panel/browser",
    "/api/panel/browser/open",
    "/api/panel/browser/navigate",
    "/api/panel/browser/close",
    "/api/panel/browser/stop",
    "/api/panel/browser/cast",
    "/api/panel/browser/screenshot",
    "/api/panel/browser/cast/stop",
    "/api/panel/txns",
    "/api/panel/txns/:id/abort",
    "/api/panel/session/:id/end",
    "/api/runs/:id",
    "/api/terminal",
    "/api/terminal/create",
    "/api/terminal/:id/write",
    "/api/terminal/:id/read",
    "/api/terminal/:id/close",
    "/api/terminal/:id/resize",
    "/panel/xterm.js",
    "/panel/addon-fit.js",
    "/panel/xterm.css",
    "/panel/panel-terminal.js",
    "/panel/panel-workspace.js",
    "/api/enroll",
    "/api/health",
    "/api/status",
    "/api/state",
    "/api/authorize",
    "/helper",
    "/mcp",
];
