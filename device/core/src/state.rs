//! The state document — the one file that answers "what is this device doing?".
//!
//! The schema is `docs/superpowers/specs/2026-10-20-the-two-runtime-architecture-design.md` §4.2.
//! A document is written only by `summrise-device` (atomically) and read only through the API; this
//! module owns its shape, not its storage.

use serde::{Deserialize, Serialize};

mod error;
mod queries;
mod service;
mod session;
mod update;

pub use error::StateError;
pub use service::{LastVerdict, Service, ServiceState, VerdictOutcome};
pub use session::{SessionKind, SessionRow, SessionState};
pub use update::{
    RolledBackArtifact, Update, UpdateCheck, UpdateCheckTrigger, UpdateOutcome, UpdatePhase,
    MAX_ROLLED_BACK,
};

/// The version of the state document this crate writes and reads.
///
/// A document declaring any other number is refused whole instead of parsed optimistically: the
/// fields below mean what this version says they mean, and a reader that guesses at a future schema
/// is how the console comes to show a confident wrong answer.
pub const SCHEMA_VERSION: u32 = 1;

/// The device's whole state: the document at `<data>/state.json` (design §4.2).
///
/// One writer (`summrise-device`, atomically), one reader path (the API); this type is the contract
/// between them, so every field is required and every unknown field is a mistake rather than an
/// extension.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct State {
    /// The schema this document is written against; [`SCHEMA_VERSION`] for a document we accept.
    pub schema: u32,
    /// The install the device runs from.
    pub install: Install,
    /// The last known-good copy the launcher restores from.
    pub baseline: Baseline,
    /// The service's liveness record.
    pub service: Service,
    /// What the device concluded about its own last start-up.
    pub last_verdict: LastVerdict,
    /// One row per session the device knows about.
    pub sessions: Vec<SessionRow>,
    /// Where an update has reached.
    pub update: Update,
    /// Artifacts the supervisor rolled back on this device, oldest first.
    ///
    /// A rollback is evidence about an *artifact*, not a version: the same version may be rebuilt
    /// and fixed, and that new digest is allowed to install. The app records one entry when it
    /// folds in a `rolled_back` swap result; the updater refuses a document whose digest is here
    /// until an operator overrides it by digest. `#[serde(default)]` keeps a document written
    /// before the field existed readable.
    #[serde(default)]
    pub rolled_back: Vec<RolledBackArtifact>,
    /// How many bytes of `<install>/repair.log` this document has already folded in.
    ///
    /// The launcher appends a record when it restores the app binary; the app consumes complete
    /// lines at start and records how far it got, so a restart does not record the same repair
    /// twice and a repair that happened while the app was down cannot be lost. `#[serde(default)]`
    /// keeps a document written before the field existed readable: zero means "nothing consumed".
    #[serde(default)]
    pub repair_offset: u64,
}

/// Where the device is installed and which release it runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Install {
    /// `<install>`, the root the launcher owns (design §4.1).
    ///
    /// A `String`, not a `Path`: the document has to mean the same thing when it is read on any
    /// host, and this crate never touches a filesystem, so it has no opinion to encode in a
    /// platform-specific path type.
    pub dir: String,
    /// The running app's release version, as the launcher passed it on the child's argv.
    pub version: String,
    /// The release channel this install follows.
    ///
    /// Left as its wire string: the update decision (design §4.4) compares it with the manifest's
    /// channel, and that comparison is where a label is accepted or refused.
    pub channel: String,
}

/// The copy of the app binary the launcher falls back to (design §4.4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Baseline {
    /// The version of the app binary in the generation the launcher boots.
    pub version: String,
    /// Hex-encoded SHA-256 of that binary; the launcher's verification is a comparison with this.
    pub sha256: String,
    /// The baseline binary's path in the generation the launcher boots.
    pub exe: String,
}

#[cfg(test)]
mod tests;
