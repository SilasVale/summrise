//! The run-limits contract's constants and the selection/answer types, split out of
//! `run_limits.rs`.
//!
//! The path and sentinel constants name the fixture and the surfaces it is checked against; the
//! key lists are the contract's closed vocabulary; [`Selection`], [`Resolved`] and [`Outcome`]
//! are what resolution and the parity check hand back.

pub(super) const CONTRACT_REL: &str = "device/run-limits/v1.json";
pub(super) const RUST_REL: &str = "device/core/src/capabilities/runs.rs";
pub(super) const TS_REL: &str = "device/console-page/web/src/runHonesty.ts";
pub(super) const DEDUPE_SENTINEL: &str = "device/device/src/runs_dedupe.rs";
pub(super) const PENDING_SENTINEL: &str = "device/device/src/runs_pending.rs";
pub(super) const EXIT_SENTINEL: &str = "device/device/src/runs_exit.rs";

pub(super) const STABLE_KEYS: [&str; 4] = ["accepted", "unknown", "replayed", "finalRecord"];
pub(super) const AXES: [&str; 3] = ["dedupe", "exit", "worker"];
pub(super) const VARIANT_KEYS: [[&str; 2]; 3] = [
    ["bootScoped64", "durable512"],
    ["detached", "supervisor"],
    ["threadFallback", "typedRefusal"],
];
pub(super) const FORBIDDEN_SHAPES: [&str; 11] = [
    "/home/", "/tmp/", "C:\\", "Bearer ", "srm_", "token=", "secret=", "rm -", "sudo ", "$(", "`",
];
pub(super) const FORBIDDEN_WORDS: [&str; 5] =
    ["succeeded", "exit 0", "completed", "sandbox", "undone"];

#[derive(Debug, PartialEq)]
pub(super) struct Selection {
    pub(super) dedupe: String,
    pub(super) exit: String,
    pub(super) worker: String,
}

#[derive(Debug, PartialEq)]
pub(super) struct Resolved {
    /// (key, sentence) in contract insertion order — the parity error lists
    /// missing keys in exactly this order.
    pub(super) sentences: Vec<(String, String)>,
    pub(super) selection: Selection,
}

#[derive(Debug, PartialEq)]
pub(super) struct Outcome {
    pub(super) sentences: Vec<(String, String)>,
    pub(super) rust_ok: bool,
    pub(super) ts_ok: bool,
    pub(super) selection: Selection,
}
