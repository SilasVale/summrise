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
use std::fmt;
use std::path::PathBuf;

use summrise_release::Channel;

use crate::entry::EntryConfig;

mod files;
mod flags;
mod parse;

pub(crate) use files::{merge_mesh_delivery, MeshDelivery};
pub use parse::Release;

/// Port the app serves on when neither `--port` nor `SUMMRISE_PORT` is set. `7737` since 2026-11-04
/// (the operator's fleet convention; `18080` before it).
pub const DEFAULT_PORT: u16 = 7_737;

/// The flag naming the console's base URL. Absent means the console link is off.
pub const CONSOLE_URL_FLAG: &str = "--console-url";

/// The flag naming the file the console's registration response was saved to.
pub const CONSOLE_TOKEN_FLAG: &str = "--console-token-file";

/// The flag naming the mesh rendezvous broker's origin. Absent means the mesh link is off.
pub const MESH_BROKER_FLAG: &str = "--mesh-broker";

/// The flag naming the mesh relay floor's address.
///
/// A relay without a broker is a configuration error rather than a silently ignored fact: the
/// relay is only reachable by a peer the rendezvous introduced, so the pair is useless alone.
pub const MESH_RELAY_FLAG: &str = "--mesh-relay";

/// The flag naming the mesh STUN reflector's address.
///
/// A STUN reflector without a broker is the same kind of half-fact as a relay without one: the
/// reflection only names the address this device publishes in the rendezvous, so there is nowhere
/// to publish it.
pub const MESH_STUN_FLAG: &str = "--mesh-stun";

/// The flag naming the mesh rendezvous brokers, comma-separated.
///
/// The legacy [`MESH_BROKER_FLAG`] is the one-element form: a config that names
/// both must agree, because an old binary would read only the legacy one.
pub const MESH_BROKERS_FLAG: &str = "--mesh-brokers";

/// The flag naming the mesh relay floors, comma-separated.
pub const MESH_RELAYS_FLAG: &str = "--mesh-relays";

/// The flag naming the broker's pinned Ed25519 public key (64 hex characters).
///
/// A pin is what makes an `https://` broker trustworthy without a CA: the client accepts the
/// certificate carrying exactly this key and nothing else. Without one the broker must stay on the
/// plaintext local/tailnet boundary.
pub const MESH_BROKER_PIN_FLAG: &str = "--mesh-broker-pin";

/// The flag naming the broker's NEXT pin, trusted during a rotation.
///
/// It is trusted *in addition* to the current pin, never instead of it: a rotation window where
/// only the new key is accepted would refuse the broker that has not switched yet.
pub const MESH_BROKER_PIN_NEXT_FLAG: &str = "--mesh-broker-pin-next";

/// The flag explicitly allowing plaintext HTTP to a non-local broker.
///
/// Off by default: plaintext to a public address leaks the lookup metadata and invites a man in
/// the middle. It exists for a broker behind an external TLS terminator, where the last hop is
/// trusted and plaintext.
pub const MESH_BROKER_ALLOW_INSECURE_FLAG: &str = "--mesh-broker-allow-insecure";

/// The flag naming the entry door's public bind address (for example `0.0.0.0:7738`).
///
/// Absent means the door is off: no certificate is read, no identity is loaded and no listener is
/// created. It is a flag and a file fact, never an environment variable, because a public listener
/// should be a deliberate operator instruction.
pub const ENTRY_BIND_FLAG: &str = "--entry-bind";

/// The flag naming the entry door's PEM certificate chain (leaf first).
pub const ENTRY_CERT_FLAG: &str = "--entry-cert";

/// The flag naming the entry door's PEM private key.
pub const ENTRY_KEY_FLAG: &str = "--entry-key";

/// The flag naming one allowed `Host` value for the entry door; it may repeat.
pub const ENTRY_HOST_FLAG: &str = "--entry-host";

/// The flag naming the one proxy address whose forwarded identity headers the door believes.
pub const ENTRY_TRUSTED_PROXY_FLAG: &str = "--entry-trusted-proxy";

/// The flag naming an operator-supplied page directory for the entry door.
pub const ENTRY_PAGE_DIR_FLAG: &str = "--entry-page-dir";

/// The flag naming the control-plane peer the entry asks for its bootstrap calls (C3-3).
pub const ENTRY_CONTROL_PLANE_FLAG: &str = "--entry-control-plane";

/// The file the entry door's facts are persisted in, under `<data>`.
///
/// The launcher and the operator write it; the app refuses a file that is not private to its
/// owner, because it names the certificate and key of a public listener.
pub const ENTRY_FILE: &str = "entry.json";

/// The environment flag that lets this device dial a peer over the mesh (P5-2). Off unless `1`.
///
/// It is an environment variable rather than a command-line flag because it gates one caller-side
/// capability, not a deployment fact: the dialing session reuses the broker, relay and identity the
/// mesh flags already name. Off is byte-for-byte today's serving link.
pub const P5_DIAL_FLAG: &str = "SUMMRISE_P5_DIAL";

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

/// The file `--install-service` / `run` persist the remote link into, under `<data>`.
///
/// The SCM starts the app from a fixed argv and its environment is not settable from
/// `--install-service`, so a supervised install must carry the console's facts (url, token file)
/// and the mesh's (broker, relay, STUN reflector) in a file the app can find from `--data`. The
/// name is the one the file has always had; it now carries both. The launcher writes it with mode
/// 0600 (Unix); the app refuses a looser one.
pub const CONSOLE_FILE: &str = "console.json";

/// The console's old port, and the one it moved to on 2026-11-04.
pub const OLD_CONSOLE_PORT: u16 = 19_000;
/// Where the console listens since 2026-11-04.
pub const CONSOLE_PORT: u16 = 7_736;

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

/// Why a command line could not produce a [`Config`].
///
/// Every variant is data: the entry point prints it, and the tests match on it instead of on
/// English.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// Neither the flag nor its environment variable was given.
    Missing {
        /// The flag's spelling, for the message.
        option: &'static str,
        /// The environment variable that would have supplied it.
        env: &'static str,
    },
    /// A value was given but is not the type the flag needs.
    Invalid {
        /// The flag's spelling, for the message.
        option: &'static str,
        /// The value as given. A port is not a secret; no other flag's value is ever printed.
        value: String,
        /// What the flag would have accepted.
        expected: &'static str,
    },
    /// An argument that is not one of the flags.
    UnknownArgument(String),
    /// A flag with no value after it.
    MissingValue(&'static str),
    /// The launcher's persisted console link could not be used.
    ConsoleFile {
        /// `<data>/console.json`.
        path: PathBuf,
        /// Why it was refused (an I/O or parse error, an insecure mode, a missing field).
        detail: String,
    },
    /// The persisted entry door configuration could not be used.
    EntryFile {
        /// `<data>/entry.json`.
        path: PathBuf,
        /// Why it was refused (an I/O or parse error, an insecure mode, an invalid value).
        detail: String,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Missing { option, env } => {
                write!(f, "missing {option} (or the {env} environment variable)")
            }
            ConfigError::Invalid {
                option,
                value,
                expected,
            } => write!(f, "{option} expects {expected}, got '{value}'"),
            ConfigError::UnknownArgument(argument) => write!(f, "unknown argument '{argument}'"),
            ConfigError::MissingValue(option) => write!(f, "{option} needs a value"),
            ConfigError::ConsoleFile { path, detail } => {
                write!(
                    f,
                    "cannot use the console link {}: {detail}",
                    path.display()
                )
            }
            ConfigError::EntryFile { path, detail } => {
                write!(
                    f,
                    "cannot use the entry door configuration {}: {detail}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for ConfigError {}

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
