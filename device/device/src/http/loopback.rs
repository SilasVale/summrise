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
    "/journal/read",
    // `/events` is mounted on both listeners with different scope and gates (hub aggregate vs
    // local self-only); the shared list below proves the public door's own names are unchanged.
    "/events",
    "/session",
    "/health",
    "/api/panel/update",
    "/api/panel",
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
    "/api/health",
    "/api/status",
    "/api/state",
    "/api/authorize",
    "/helper",
    // The local page's own MCP door: served under the local browser gate and never at the entry.
    "/api/local/mcp",
    // The page's DSH-connect config copy and the supported previous-version rollback: local
    // browser gate only; the AI doors never reach them.
    "/api/local/connect",
    "/api/local/install-token/rotate",
    "/api/local/update",
    "/api/local/update/rollback",
    // The local-first group proxy: the page's group routes under the local browser gate, and the
    // AI-client fleet-token gateway (`/mcp/all`) beside `/mcp` outside the install-token gate.
    "/api/group/status",
    "/api/group/fleet",
    "/api/group/audit",
    "/api/group/tokens",
    "/api/group/tokens/:id",
    "/api/group/epoch",
    "/api/group/epoch/bump",
    "/api/group/compact",
    "/api/group/policy",
    "/api/group/mcp",
    "/api/group/join",
    "/api/group/create",
    "/api/group/enroll",
    "/api/group/invite",
    "/api/group/invites",
    "/api/group/invites/:id/revoke",
    "/api/group/promote",
    "/api/group/accept",
    "/api/group/pair",
    "/api/group/pair/redeem",
    "/api/group/rename",
    "/api/group/leave",
    "/api/group/machines/:id/remove",
    "/api/group/proposals",
    "/api/group/proposals/import",
    "/api/group/proposals/export",
    "/api/group/proposals/:id/sign",
    "/api/group/proposals/:id/withdraw",
    "/api/group/proposals/:id/decline",
    "/api/group/recovery",
    "/api/group/recovery/export",
    "/api/group/recovery/import",
    "/api/group/recovery/accept",
    "/api/group/sync",
    "/mcp/all",
    "/mcp",
];
