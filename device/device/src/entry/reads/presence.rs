//! The tri-state presence fact a read can act on (R1): `Online`, `Offline` or `Unknown`.
//!
//! `Offline` is the only state that changes behavior before a dial: it answers the closed 503 with
//! zero dial and zero ingress row. `Online` and `Unknown` both attempt the real dial, whose
//! failure is the same closed 503/504 plus one ingress row; a read never fabricates an online
//! answer and never fabricates an offline one.
//!
//! Production boots with no read-presence source wired at the hub entry: `hub.rs` attaches self
//! presence to the control seam (`/fleet`/`/health`) only, and the read adapter reports `Unknown`,
//! so every remote read is dial-decided. Tests inject `Online`/`Offline` through the `ReadControl`
//! seam; no test-only env or file switch exists.

/// What the hub knows about a target's readiness before deciding whether to dial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Online is the injected seam; production reports Unknown until M4a/M6 wires presence
pub(crate) enum ReadPresence {
    /// The target is reachable now; a read attempts its dial (and still handles a dial failure).
    Online,
    /// The target is known not to be reachable; a read answers closed 503 with zero dial/row.
    Offline,
    /// No presence fact: the dial itself decides (the production default).
    Unknown,
}

impl ReadPresence {
    /// Whether a read may dial this target. Only `Offline` refuses before the dial.
    pub(crate) fn dials(self) -> bool {
        !matches!(self, ReadPresence::Offline)
    }
}
