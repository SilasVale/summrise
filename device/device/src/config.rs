//! Command-line and environment configuration for the app.
//!
//! The launcher starts the app with `--install`, `--data`, `--port`, `--release-version`,
//! `--release-sha` and `--release-channel`; an operator may add `--token-file`, `--files-root`,
//! `--files-shared-root` (a second, named `shared` root such as `H:\tmp`) or
//! `--mesh-broker`/`--mesh-relay`/`--mesh-stun`. A human starting it by hand may set most facts
//! through the environment. Flags win over the environment, one spelling for each fact, and a
//! missing install or data directory is a typed error rather than a panic: a service that panics
//! on a bad command line leaves nothing in the event log that a reader can act on.
//!
//! S5 P4 removed the device→console link configuration (`--console-url`, `--console-token-file`,
//! `SUMMRISE_CONSOLE_URL`, `SUMMRISE_CONSOLE_TOKEN_FILE`): a machine reaches the hub over the mesh.
//! 2.2.0 also retired the public console origin: a deployment link's `url` member is tolerated and
//! ignored, and the device reports no hub origin.
//!
//! The three release facts are the launcher's reading of the signed baseline sidecar, so a device
//! updated to a canary build reports `canary` in its state document and `/api/health` rather than
//! labelling every build stable.

mod console_file;
mod consts;
mod error;
mod flags;
mod mesh_delivery;
mod parse;
mod release;
pub(crate) mod role_file;
mod types;

pub use consts::*;
pub use error::ConfigError;
pub(crate) use mesh_delivery::{merge_mesh_delivery, MeshDelivery};
pub use release::Release;
pub use role_file::{Role, RoleConfig};
pub use types::Config;

#[cfg(test)]
mod tests {
    use super::{Config, ConfigError};
    use std::collections::HashMap;
    use std::ffi::OsString;

    pub(super) fn parse(args: &[&str], env: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let env: HashMap<String, OsString> = env
            .iter()
            .map(|(name, value)| ((*name).to_owned(), OsString::from(*value)))
            .collect();
        Config::parse(
            args.iter().map(|argument| OsString::from(*argument)),
            move |name| env.get(name).cloned(),
        )
    }
}
