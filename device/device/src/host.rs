//! What machine is this: the facts an operator needs before a device's report means anything.
//!
//! The console shows a device as "online, version N", which answers "is the app running" and not
//! "what am I looking at". The facts here are the other half: the operating system and uptime, the
//! memory and disk the device is sharing, and the sessions — including the one the helper runs in,
//! because "the desktop cannot be captured" is a property of a session, not of a device.
//!
//! Everything is best-effort. A fact that cannot be read is reported as zero, an empty list or null
//! rather than failing the call: a device that answers with five of six facts is more useful than one
//! that refuses to say anything.
//!
//! The `update` block is the launcher's records — its three baseline generations, its last swap and
//! its repairs — read for display. Nothing here verifies a signature or replays a swap: the launcher
//! wrote these files, and the facts report what it wrote.
//!
//! One fact is not a file: the five-minute `SummriseRepair` task's health (`repair_task`) is the
//! machine's Task Scheduler answer — whether it is registered, its last run and result, and its next
//! run. It is what makes a dead safety net visible on the Machine tab.
//!
//! The console status frame that carried the device's own `update` story retired with the console
//! channel (S5 P4); the launcher's records below remain the facts a display reads. The device's
//! running version and last verdict are in the state document and the panel's own state reads.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use crate::store::{read_pointer, PointerVersion, PREVIOUS_POINTER, VERSIONS_DIR, VERSION_SIDECAR};
use crate::update::{swap_result_path, SwapOutcome, SwapResult};

mod facts;

pub use facts::*;

mod update;

pub(crate) use update::*;

mod platform;

pub use platform::*;

#[cfg(test)]
mod tests;
