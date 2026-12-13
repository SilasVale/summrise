//! Command-line and environment configuration for the app.
//!
//! The launcher starts the app with `--install`, `--data`, `--port`, `--release-version`,
//! `--release-sha` and `--release-channel`; an operator may add `--token-file`, `--files-root`,
//! `--files-shared-root` (a second, named `shared` root such as `H:\tmp`),
//! `--console-url`/`--console-token-file` or `--mesh-broker`/`--mesh-relay`/`--mesh-stun`. A human
//! starting it by hand may set most facts through the environment. Flags win over the
//! environment, one spelling for each fact, and a missing install or data directory is a typed
//! error rather than a panic: a service that panics on a bad command line leaves nothing in the
//! event log that a reader can act on.
//!
//! The three release facts are the launcher's reading of the signed baseline sidecar, so a device
//! updated to a canary build reports `canary` in its state document and `/api/health` rather than
//! labelling every build stable.

use std::ffi::OsString;
use std::path::PathBuf;

use summrise_release::Channel;

use crate::entry::EntryConfig;

mod consts;
mod error;
mod files;
mod flags;
mod parse;

pub use consts::*;
pub use error::ConfigError;
pub(crate) use files::{merge_mesh_delivery, MeshDelivery};
pub use parse::Release;

/// Whether one `SUMMRISE_P5_DIAL` value enables the dial: exactly `1`, and nothing else.
///
/// The pure parse is what the tests pin, without mutating the process environment.
pub fn p5_dial(value: Option<&std::ffi::OsStr>) -> bool {
    value == Some(std::ffi::OsStr::new("1"))
}

/// Whether this process may dial a peer over the mesh.
pub fn p5_dial_enabled() -> bool {
    p5_dial(std::env::var_os(P5_DIAL_FLAG).as_deref())
}

/// Everything the app needs to start: where it lives, where it writes, and where the token is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The install root the launcher owns (design §4.1).
    pub install: PathBuf,
    /// The data directory `<data>/state.json` is written under.
    pub data: PathBuf,
    /// The loopback port the HTTP API serves on.
    pub port: u16,
    /// The file holding the install token; the launcher does not pass it, so it defaults under
    /// `<data>`.
    pub token_file: PathBuf,
    /// The root the `files` capability is sandboxed to; defaults to `<data>/workspace`.
    pub files_root: PathBuf,
    /// An optional second, operator-configured root (`--files-shared-root`, e.g. `H:\tmp`). It is
    /// exposed to `files.*` as `root: "shared"` and never enabled by the AI: only this flag does.
    pub files_shared_root: Option<PathBuf>,
    /// `--release-version` from the launcher, or `None` for a standalone development start.
    pub release_version: Option<String>,
    /// `--release-sha` from the launcher, or `None` for a standalone development start.
    pub release_sha: Option<String>,
    /// `--release-channel` from the launcher, or `None` for a standalone development start.
    pub release_channel: Option<Channel>,
    /// Whether the process that started this one supervises it (`SUMMRISE_SUPERVISED=1`, set by the
    /// launcher for its child). Only a supervised app may exit after a panel enrollment: a process an
    /// operator started by hand would not come back.
    pub supervised: bool,
    /// The console's base URL, when the console link is on.
    ///
    /// Both console facts are optional, and they are all-or-nothing: a URL without the token file
    /// (or the reverse) is a configuration error, not a silently disabled feature.
    pub console_url: Option<String>,
    /// The file holding the console registration response (`id` and `token`).
    pub console_token_file: Option<PathBuf>,
    /// Whether a plaintext `ws://` channel to a host that is not this machine is allowed.
    ///
    /// Off by default: the registration token crosses the link, so plaintext to another machine is a
    /// credential on the wire. A URL named on the command line is explicit operator intent and counts
    /// as an allowance; a `console.json` must say `"allow_plaintext": true`, which enrollment writes
    /// when it was given `--allow-plaintext`.
    pub console_allow_plaintext: bool,
    /// The mesh rendezvous brokers, comma-separated, when the mesh link is on.
    ///
    /// It is kept as the operator wrote it and validated where the link is built: the mesh knows
    /// what a broker URL is, and this type would only repeat it. A single
    /// origin (the legacy member) is the one-element set.
    pub mesh_broker: Option<String>,
    /// The mesh relay floors, comma-separated, when configured.
    ///
    /// `None` with a broker is a direct-only mesh: a connect that needs the relay fails with a
    /// typed error instead of waiting for a floor that is not there.
    pub mesh_relay: Option<String>,
    /// The mesh STUN reflector's address, when one is configured.
    ///
    /// It is kept as the operator wrote it and parsed where the link is built, like the relay.
    /// `None` publishes the bound address only.
    pub mesh_stun: Option<String>,
    /// The broker's pinned Ed25519 public key as 64 hex characters, when one is configured.
    ///
    /// Kept as the operator wrote it (a flag, the environment, or `<data>/console.json`) and
    /// validated where the link is built: the mesh crate owns what a usable pin is.
    pub mesh_broker_pin: Option<String>,
    /// The broker's next pin (a rotation), trusted before the broker presents it.
    pub mesh_broker_pin_next: Option<String>,
    /// Whether plaintext HTTP to a non-local broker was explicitly allowed.
    pub mesh_broker_allow_insecure: bool,
    /// The public entry door's facts. The default is the door off.
    pub entry: EntryConfig,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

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

    // ─────────────────────────────────────────────────────────────────────────────────────────────
    // C3: the console link a supervised install carries
    // ─────────────────────────────────────────────────────────────────────────────────────────────

    #[test]
    fn the_p5_dial_flag_is_on_only_for_exactly_one() {
        use std::ffi::OsStr;

        assert!(p5_dial(Some(OsStr::new("1"))), "exactly `1` enables it");
        for value in ["0", "true", "yes", "", "01", "2"] {
            assert!(
                !p5_dial(Some(OsStr::new(value))),
                "{value:?} must not enable the dial"
            );
        }
        assert!(!p5_dial(None), "an unset flag is off");
    }
}
