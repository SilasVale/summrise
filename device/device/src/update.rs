//! The update stager: verify a release, and only then put it on disk (design §4.4).
//!
//! The order below is the security property, not an implementation detail:
//!
//! 1. the version is a plain `major.minor.patch`, so it cannot name a path outside the install;
//! 2. the channel is one of the two release channels;
//! 3. the manifest's ed25519 signature verifies over `"{version}\n{channel}\n{sha256}"`;
//! 4. the artifact's sha256 is the one the manifest names;
//! 5. the version is not below the manifest's `minVersion`.
//!
//! Only after all five pass does [`stage`] write the artifact and its sidecar. A refused update
//! leaves the filesystem as it was: no artifact, no sidecar, no directory.
//!
//! **The layout decides the destination (2026-11-05 design).** [`stage`] takes the install root, not
//! two output paths, and reads the one difference between the two layouts: `<install>/current.txt`.
//!
//! - Without it, the pre-versioned pair is written: `<install>/summrise-device.new.exe` and
//!   `<install>/summrise-device.new.json`. [`request_swap`] then writes the request the supervisor
//!   polls, and [`await_swap_result`] reads the answer.
//! - With it, the verified pair goes into `<install>/versions/<version>/` — never over an existing
//!   version directory with different bytes — and [`hand_off`] runs the launcher's
//!   `--install-version` (or `--apply` when the service must restart). The two modes spell the one
//!   staged file differently: `--install-version` is handed the version directory and reads
//!   `summrise-device.exe` inside it, `--apply` is handed that file. A version directory is built
//!   under a temporary name and renamed into place, so a refused download leaves no half-version.
//!
//! The app binary, the baseline and the launcher's other files are unreachable from here by
//! construction. The launcher re-verifies the sidecar before it installs, so signing the channel into
//! the message means a canary artifact cannot be replayed as a stable one.

// The tests submodules reach these through `use super::*`; production code imports what it needs
// where it lives, so the glob-only ones are gated to the test build.
#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::io::{self, Write};
#[cfg(test)]
use std::path::Path;
#[cfg(test)]
use std::time::{Duration, Instant};

#[cfg(test)]
use summrise_core::manifest::Manifest;

mod release;
pub use release::*;
mod swap;
pub use swap::*;
mod handoff;
pub use handoff::*;

mod helpers;
pub(crate) use helpers::*;

mod browser_pack;
pub use browser_pack::*;

#[cfg(test)]
pub(crate) mod fixtures;

#[cfg(test)]
mod tests;
