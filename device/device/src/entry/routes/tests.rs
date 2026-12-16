//! The route matrix's tests: the shared inventory fixture and one submodule per cluster.
//!
//! The assertions are the ones the pre-split inline module held, verbatim; only the module they
//! live in moved. A submodule's `use super::*;` reaches this module's fixture through the glob.

use axum::http::Method;

use super::*;

/// The 43 method+path pairs left of `r48-route-inventory.md:26-87` after S4b retired `/denials`,
/// S5 retired the ops, terminal-stream, evidence-shot and fleet-tools rows, and S5 P4 retired the
/// device channel (`devices.channel`), plus the 13 control rows C5b M3b added to the hub entry
/// matrix, copied by hand.
///
/// The second copy is the point: the matrix and the inventory are written independently, so a
/// row lost or invented in either shows up as a mismatch.
const INVENTORY: &[(&str, &str)] = &[
    ("GET", "/health"),
    ("POST", "/auth"),
    ("GET", "/next"),
    ("GET", "/session"),
    ("POST", "/logout"),
    ("POST", "/enroll"),
    ("GET", "/enroll/status"),
    ("POST", "/devices"),
    ("GET", "/mesh"),
    ("GET", "/fleet/:id/mesh"),
    ("GET", "/fleet"),
    ("POST", "/fleet/:id/name"),
    ("GET", "/fleet/:id/connections"),
    ("POST", "/fleet/:id/connections"),
    ("DELETE", "/fleet/:id/connections/:connection"),
    ("DELETE", "/fleet/:id"),
    ("GET", "/tools"),
    ("POST", "/grants"),
    ("GET", "/tokens"),
    ("POST", "/tokens"),
    ("DELETE", "/tokens/:id"),
    ("POST", "/tokens/:id/rotate"),
    ("GET", "/workspace"),
    ("POST", "/workspace/policy"),
    ("POST", "/workspace/grants"),
    ("POST", "/workspace/grants/revoke"),
    ("POST", "/workspace/services"),
    ("POST", "/workspace/services/revoke"),
    ("POST", "/workspace/shares"),
    ("POST", "/workspace/shares/revoke"),
    ("GET", "/workspace/mesh"),
    ("POST", "/workspace/mesh"),
    ("DELETE", "/workspace/mesh"),
    ("GET", "/members"),
    ("POST", "/members/join-codes"),
    ("POST", "/members/:id/role"),
    ("POST", "/members/:id/remove"),
    ("POST", "/principal/assertion"),
    ("POST", "/mcp"),
    ("POST", "/mcp/all"),
    ("POST", "/mcp/:id"),
    ("GET", "/terminal/:device/:session/stream"),
    ("GET", "/audit"),
    ("GET", "/installer"),
    ("GET", "/installer/download"),
    ("GET", "/audit/export"),
    ("GET", "/audit/source"),
    ("GET", "/audit/day"),
    ("GET", "/audit/join"),
    ("GET", "/journal/read"),
    ("GET", "/journal/day"),
    ("GET", "/"),
    ("GET", "/favicon.ico"),
    ("GET", "/assets/icon.png"),
    ("GET", "/app"),
    ("GET", "/events"),
];

/// The entry-local row that is not in the console inventory.
const ENTRY_LOCAL_ADDITION: (&str, &str) = ("GET", "/entry/identity");

/// One concrete path for a pattern: every `:name` segment becomes `x`.
fn concrete(pattern: &str) -> String {
    pattern
        .split('/')
        .map(|segment| {
            if segment.starts_with(':') {
                "x"
            } else {
                segment
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

mod classify;
mod matrix;
