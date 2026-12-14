//! The plugin supervisor (design §8.2): the registry of installed plugins, and the state machine that
//! keeps each one alive.
//!
//! A plugin is a directory with a `plugin.json`; installing it *registers the path*. The directory
//! stays the developer's, removal never deletes it, and nothing is copied. The state machine is the
//! spec's diagram made real:
//!
//! ```text
//! add -> validate -> spawn -> initialize -> tools/list -> Running
//!                                     | failure          | ping x 3 failed / crash
//!                                     v                  v
//!                                  Failed <- backoff restart (1s,2s,4s,8s,16s,30s cap)
//!                                     |
//!                                     +-- manual restart
//! remove / shutdown -> close stdin -> grace -> kill
//! ```
//!
//! Every spawn goes through [`Launcher`], a one-method boundary. Production uses [`ProcessLauncher`]
//! (`tokio::process`); the tests replace it with a scripted peer over `tokio::io::duplex`. The
//! protocol is not replaced: both sides construct the real [`Session`], so the state machine is
//! proven against the code production runs.
//!
//! **Nothing here outlives the host.** The supervisor holds a `Weak`, so dropping the last host drops
//! the state — and with it the real child, whose command is built with `kill_on_drop`. [`stop_all`]
//! is the orderly path (close stdin, grace, kill) and is called on the device's shutdown.

use std::sync::{Arc, OnceLock};

mod launch;

pub use launch::{ChildProcess, LaunchSpec, Launched, Launcher, ProcessLauncher};

mod error;

pub use error::PluginError;

mod types;

pub use types::{Options, PluginInspection, PluginState, PluginStatus, PluginToolView};

mod registry;

mod inner;

use inner::Inner;

mod api;

/// The installed plugins and their supervisor.
pub struct PluginHost {
    inner: Arc<Inner>,
    /// The process's event bus, attached once the process has one. A host without it is silent,
    /// which is what tests and standalone callers want.
    bus: OnceLock<Arc<summrise_bus::Bus>>,
}

#[cfg(test)]
mod tests;
