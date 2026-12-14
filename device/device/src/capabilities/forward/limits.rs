//! The forward capability's bounds: table and log files, rule and probe caps,
//! the bind ladder, and the permanent-bind classifier.
//!
//! Extracted from `forward.rs`; the parent re-exports the public constants, so
//! their `forward::*` paths are unchanged.

use super::*;

/// The file, under `<data>`, the rule table is persisted to.
pub(super) const FORWARDS_FILE: &str = "forwards.json";

/// The device's audit log; a rule's own events land here beside the call records.
pub(super) const EVENTS_FILE: &str = "events.jsonl";

/// The same 64 MB the device's audit rotates `events.jsonl` at (`mcp/audit.rs`). Stated
/// here rather than referenced because the audit's constant is private to that module: a rule and
/// the audit writing one file must agree on the number, and this is the copy that says so.
pub const EVENTS_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// How many rules one device carries. Small on purpose: every rule is a listening port and an SSH
/// hop, and an operator's forward table is a handful of entries.
pub const RULES_MAX: usize = 4;

/// The bind ladder, in milliseconds. An immediate first attempt, then backoff, then give up: a
/// permanent conflict must leave the row VISIBLE with its error instead of spinning.
pub const BIND_RETRY_MS: [u64; 4] = [0, 1_000, 5_000, 15_000];

/// The default (and floor) probe interval: the same value the monitor capability enforces.
pub const DEFAULT_PROBE_INTERVAL_MS: u64 = MIN_INTERVAL_MS;

/// The longest a single probe may hold a task. A dead `via` must bound the probe, not the process.
pub const MAX_PROBE_TIMEOUT_MS: u64 = 30_000;

/// The longest a single bounded-restart delay may be: the ladder's own last step.
pub const MAX_BACKOFF_MS: u64 = 15_000;

/// The restart cap. A spent budget leaves a visible row; it never becomes an infinite loop.
pub const MAX_RESTARTS: u8 = 4;

/// How much of an HTTP probe body is read before judging `expect` — the monitor's own cap.
pub(super) const PROBE_BODY_CAP: usize = 256 * 1024;

/// Whether a bind failure cannot change by waiting.
///
/// **TWO REASONS, AND THEY ARE THE WHOLE LIST THIS BUILD CAN NAME.** `AddrNotAvailable` means no
/// interface on this machine carries the address — an address that is not here will never be here.
/// `PermissionDenied` means this process may not bind the port (a port below 1024 on Unix, or a
/// Windows reservation): the device's own privilege does not change between attempts.
///
/// A busy port is deliberately NOT on the list: it is the one case the ladder exists for.
pub(super) fn is_permanent_bind(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::AddrNotAvailable | std::io::ErrorKind::PermissionDenied
    )
}

/// How long one accepted connection's SSH opening may take before it is abandoned.
///
/// The SSH capability has its own connect bound; this one is the rule's, and it exists so a `via`
/// that has stopped answering cannot accumulate accepted connections holding file handles.
pub(super) const OPEN_TIMEOUT_MS: u64 = 30_000;
