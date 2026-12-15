//! The assembled configuration: every fact the app starts with, as one value.
//!
//! Built by [`Config::parse`](super::Config::parse) from the command line, the environment and the
//! persisted files, then read by the rest of the app. Each field is an operator fact, not derived
//! state, so its doc says where it came from when that is not obvious.

use std::path::PathBuf;

use summrise_release::Channel;

use super::role_file::RoleConfig;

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
    /// The role facts: node (default) or hub, with the hub entry and control deployment facts
    /// when this process is the hub. Resolved from `<data>/role.json` and the dev/test flags.
    pub role: RoleConfig,
}
