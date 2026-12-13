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
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use summrise_release::Channel;

use crate::entry::EntryConfig;

mod files;

pub(crate) use files::{merge_mesh_delivery, MeshDelivery};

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

/// The release facts the running build was started from (fix design F6).
///
/// The launcher passes these on the child's argv from the signed baseline sidecar. They are the
/// single answer to "which release is this process?" — the state document and `/api/health` report
/// them, rather than each re-deriving a version from its own compile time. The channel is part of
/// the signed release identity: a canary sidecar must not be recorded as a stable install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// The release version, e.g. `2.0.3`.
    pub version: String,
    /// Lower-hex SHA-256 of the app binary the launcher installed.
    pub sha256: String,
    /// The release channel the booted sidecar names: `stable` or `canary`.
    pub channel: String,
}

impl Release {
    /// The facts of a standalone development start: this build's crate version, no digest because
    /// nothing verified a downloaded pair, and the stable channel because nothing opted in.
    pub fn standalone() -> Release {
        Release {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            sha256: String::new(),
            channel: Channel::Stable.as_str().to_owned(),
        }
    }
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

impl Config {
    /// Build the configuration from the process command line and environment.
    ///
    /// The persisted remote link is the last source consulted: an explicit flag or a `SUMMRISE_*`
    /// variable is an operator's direct instruction and must win over a file a previous install
    /// wrote, per feature.
    pub fn from_args() -> Result<Config, ConfigError> {
        let mut config = Config::parse(std::env::args_os().skip(1), |name| std::env::var_os(name))?;
        config.resolve_console_file()?;
        config.resolve_entry_file()?;
        Ok(config)
    }

    /// The testable half of [`Config::from_args`]: an argument list and an environment lookup.
    ///
    /// `env` is a function rather than a snapshot so the caller decides which facts exist; the
    /// process environment is one caller and a `HashMap` in a test is another.
    pub fn parse<I>(args: I, env: impl Fn(&str) -> Option<OsString>) -> Result<Config, ConfigError>
    where
        I: IntoIterator<Item = OsString>,
    {
        let mut install = None;
        let mut data = None;
        let mut port = None;
        let mut token_file = None;
        let mut files_root = None;
        let mut files_shared_root = None;
        let mut release_version = None;
        let mut release_sha = None;
        let mut release_channel = None;
        let mut console_url: Option<String> = None;
        let mut console_token_file: Option<PathBuf> = None;
        let mut mesh_broker: Option<String> = None;
        let mut mesh_brokers: Option<String> = None;
        let mut mesh_relay: Option<String> = None;
        let mut mesh_relays: Option<String> = None;
        let mut mesh_stun: Option<String> = None;
        let mut mesh_broker_pin: Option<String> = None;
        let mut mesh_broker_pin_next: Option<String> = None;
        let mut mesh_broker_allow_insecure = false;
        let mut entry = EntryConfig::default();

        // The launcher's own mark, not an inference from the argv: a hand-started process given the
        // launcher's release flags is still not supervised, and must not exit after an enrollment.
        let supervised = env("SUMMRISE_SUPERVISED")
            .and_then(|value| value.to_str().map(|text| text == "1"))
            .unwrap_or(false);

        let mut arguments = args.into_iter();
        while let Some(argument) = arguments.next() {
            let flag = argument.to_str().and_then(Flag::parse).ok_or_else(|| {
                ConfigError::UnknownArgument(argument.to_string_lossy().into_owned())
            })?;
            let value = match flag {
                // The one switch: bare, so it is answered before a value is read.
                Flag::MeshBrokerAllowInsecure => {
                    mesh_broker_allow_insecure = true;
                    continue;
                }
                _ => arguments
                    .next()
                    .ok_or(ConfigError::MissingValue(flag.name()))?,
            };
            match flag {
                Flag::Install => install = Some(PathBuf::from(value)),
                Flag::Data => data = Some(PathBuf::from(value)),
                Flag::Port => port = Some(parse_port(&value)?),
                Flag::TokenFile => token_file = Some(PathBuf::from(value)),
                Flag::FilesRoot => files_root = Some(PathBuf::from(value)),
                Flag::FilesSharedRoot => files_shared_root = Some(PathBuf::from(value)),
                Flag::ReleaseVersion => release_version = Some(text_value(&value, flag.name())?),
                Flag::ReleaseSha => release_sha = Some(text_value(&value, flag.name())?),
                Flag::ReleaseChannel => release_channel = Some(parse_channel(&value)?),
                Flag::ConsoleUrl => console_url = Some(text_value(&value, flag.name())?),
                Flag::ConsoleToken => console_token_file = Some(PathBuf::from(value)),
                Flag::MeshBroker => mesh_broker = Some(text_value(&value, flag.name())?),
                Flag::MeshBrokers => mesh_brokers = Some(text_value(&value, flag.name())?),
                Flag::MeshRelay => mesh_relay = Some(text_value(&value, flag.name())?),
                Flag::MeshRelays => mesh_relays = Some(text_value(&value, flag.name())?),
                Flag::MeshStun => mesh_stun = Some(text_value(&value, flag.name())?),
                Flag::MeshBrokerPin => mesh_broker_pin = Some(text_value(&value, flag.name())?),
                Flag::MeshBrokerPinNext => {
                    mesh_broker_pin_next = Some(text_value(&value, flag.name())?)
                }
                Flag::EntryBind => {
                    entry.public_bind = Some(parse_socket_addr(&value, ENTRY_BIND_FLAG)?)
                }
                Flag::EntryCert => entry.tls_cert_file = Some(PathBuf::from(value)),
                Flag::EntryKey => entry.tls_key_file = Some(PathBuf::from(value)),
                Flag::EntryHost => entry.allowed_hosts.push(text_value(&value, flag.name())?),
                Flag::EntryTrustedProxy => {
                    entry.trusted_proxy = Some(parse_ip_addr(&value, ENTRY_TRUSTED_PROXY_FLAG)?)
                }
                Flag::EntryPageDir => entry.page_dir = Some(PathBuf::from(value)),
                Flag::EntryControlPlane => {
                    entry.control_plane = Some(text_value(&value, flag.name())?)
                }
                Flag::MeshBrokerAllowInsecure => unreachable!("handled before the value is read"),
            }
        }

        let install = install
            .or_else(|| env("SUMMRISE_INSTALL").map(PathBuf::from))
            .ok_or(ConfigError::Missing {
                option: "--install",
                env: "SUMMRISE_INSTALL",
            })?;
        let data = data
            .or_else(|| env("SUMMRISE_DATA").map(PathBuf::from))
            .ok_or(ConfigError::Missing {
                option: "--data",
                env: "SUMMRISE_DATA",
            })?;
        let port = match port {
            Some(port) => port,
            None => match env("SUMMRISE_PORT") {
                Some(value) => parse_port(&value)?,
                None => DEFAULT_PORT,
            },
        };
        let token_file = token_file
            .or_else(|| env("SUMMRISE_TOKEN_FILE").map(PathBuf::from))
            .unwrap_or_else(|| data.join("token"));
        // The default is inside the data directory: one directory the uninstaller and the backup
        // already know about. An operator can move the sandbox with --files-root, never widen it.
        let files_root = files_root
            .or_else(|| env("SUMMRISE_FILES_ROOT").map(PathBuf::from))
            .unwrap_or_else(|| data.join("workspace"));
        let files_shared_root =
            files_shared_root.or_else(|| env("SUMMRISE_FILES_SHARED_ROOT").map(PathBuf::from));

        let console_url = console_url.or_else(|| {
            env("SUMMRISE_CONSOLE_URL").and_then(|value| value.to_str().map(str::to_owned))
        });
        let console_token_file =
            console_token_file.or_else(|| env("SUMMRISE_CONSOLE_TOKEN_FILE").map(PathBuf::from));
        match (&console_url, &console_token_file) {
            (None, None) => {}
            (Some(_), Some(_)) => {}
            (None, Some(_)) => {
                return Err(ConfigError::Missing {
                    option: CONSOLE_URL_FLAG,
                    env: "SUMMRISE_CONSOLE_URL",
                })
            }
            (Some(_), None) => {
                return Err(ConfigError::Missing {
                    option: CONSOLE_TOKEN_FLAG,
                    env: "SUMMRISE_CONSOLE_TOKEN_FILE",
                })
            }
        }

        let mesh_broker = mesh_broker.or_else(|| {
            env("SUMMRISE_MESH_BROKER").and_then(|value| value.to_str().map(str::to_owned))
        });
        let mesh_brokers = mesh_brokers.or_else(|| {
            env("SUMMRISE_MESH_BROKERS").and_then(|value| value.to_str().map(str::to_owned))
        });
        let mesh_relay = mesh_relay.or_else(|| {
            env("SUMMRISE_MESH_RELAY").and_then(|value| value.to_str().map(str::to_owned))
        });
        let mesh_relays = mesh_relays.or_else(|| {
            env("SUMMRISE_MESH_RELAYS").and_then(|value| value.to_str().map(str::to_owned))
        });
        let mesh_stun = mesh_stun.or_else(|| {
            env("SUMMRISE_MESH_STUN").and_then(|value| value.to_str().map(str::to_owned))
        });
        let mesh_broker = reconcile_endpoints(mesh_broker, mesh_brokers, MESH_BROKERS_FLAG)?;
        let mesh_relay = reconcile_endpoints(mesh_relay, mesh_relays, MESH_RELAYS_FLAG)?;
        if (mesh_relay.is_some() || mesh_stun.is_some()) && mesh_broker.is_none() {
            // A relay is the floor a rendezvous fallback lands on, and a STUN reflector only
            // names the address this device publishes there. Without a broker neither could ever
            // be used: the operator named half of a feature, and serving as if they had named
            // none is the silent failure this refuses.
            return Err(ConfigError::Missing {
                option: MESH_BROKER_FLAG,
                env: "SUMMRISE_MESH_BROKER",
            });
        }

        let console_allow_plaintext = console_url.is_some();
        // A Host header is case-insensitive and every browser lowercases it: normalize the
        // allowlist here, whether a value came from `--entry-host` or the file, so a mixed-case
        // flag still matches the header it is compared with.
        entry.allowed_hosts = entry
            .allowed_hosts
            .iter()
            .map(|host| host.trim().to_ascii_lowercase())
            .filter(|host| !host.is_empty())
            .collect();
        Ok(Config {
            install,
            data,
            port,
            token_file,
            files_root,
            files_shared_root,
            release_version,
            release_sha,
            release_channel,
            supervised,
            console_allow_plaintext,
            console_url,
            console_token_file,
            mesh_broker,
            mesh_relay,
            mesh_stun,
            mesh_broker_pin,
            mesh_broker_pin_next,
            mesh_broker_allow_insecure,
            entry,
        })
    }

    /// The release facts this process was started with.
    ///
    /// The launcher always passes all three flags; a standalone start passes none and gets the crate
    /// version with an empty digest and the stable channel, because a development process has no
    /// verified release pair to claim and has opted into nothing.
    pub fn release(&self) -> Release {
        let standalone = Release::standalone();
        Release {
            version: self.release_version.clone().unwrap_or(standalone.version),
            sha256: self.release_sha.clone().unwrap_or(standalone.sha256),
            channel: self
                .release_channel
                .unwrap_or(Channel::Stable)
                .as_str()
                .to_owned(),
        }
    }
}

/// The flags the app accepts, so an unknown argument can be refused by name.
#[derive(Clone, Copy)]
enum Flag {
    Install,
    Data,
    Port,
    TokenFile,
    FilesRoot,
    FilesSharedRoot,
    ReleaseVersion,
    ReleaseSha,
    ReleaseChannel,
    ConsoleUrl,
    ConsoleToken,
    MeshBroker,
    MeshBrokers,
    MeshRelay,
    MeshRelays,
    MeshStun,
    MeshBrokerPin,
    MeshBrokerPinNext,
    MeshBrokerAllowInsecure,
    EntryBind,
    EntryCert,
    EntryKey,
    EntryHost,
    EntryTrustedProxy,
    EntryPageDir,
    EntryControlPlane,
}

impl Flag {
    fn parse(argument: &str) -> Option<Flag> {
        match argument {
            "--install" => Some(Flag::Install),
            "--data" => Some(Flag::Data),
            "--port" => Some(Flag::Port),
            "--token-file" => Some(Flag::TokenFile),
            "--files-root" => Some(Flag::FilesRoot),
            "--files-shared-root" => Some(Flag::FilesSharedRoot),
            "--release-version" => Some(Flag::ReleaseVersion),
            "--release-sha" => Some(Flag::ReleaseSha),
            "--release-channel" => Some(Flag::ReleaseChannel),
            CONSOLE_URL_FLAG => Some(Flag::ConsoleUrl),
            CONSOLE_TOKEN_FLAG => Some(Flag::ConsoleToken),
            MESH_BROKER_FLAG => Some(Flag::MeshBroker),
            MESH_BROKERS_FLAG => Some(Flag::MeshBrokers),
            MESH_RELAY_FLAG => Some(Flag::MeshRelay),
            MESH_RELAYS_FLAG => Some(Flag::MeshRelays),
            MESH_STUN_FLAG => Some(Flag::MeshStun),
            MESH_BROKER_PIN_FLAG => Some(Flag::MeshBrokerPin),
            MESH_BROKER_PIN_NEXT_FLAG => Some(Flag::MeshBrokerPinNext),
            MESH_BROKER_ALLOW_INSECURE_FLAG => Some(Flag::MeshBrokerAllowInsecure),
            ENTRY_BIND_FLAG => Some(Flag::EntryBind),
            ENTRY_CERT_FLAG => Some(Flag::EntryCert),
            ENTRY_KEY_FLAG => Some(Flag::EntryKey),
            ENTRY_HOST_FLAG => Some(Flag::EntryHost),
            ENTRY_TRUSTED_PROXY_FLAG => Some(Flag::EntryTrustedProxy),
            ENTRY_PAGE_DIR_FLAG => Some(Flag::EntryPageDir),
            ENTRY_CONTROL_PLANE_FLAG => Some(Flag::EntryControlPlane),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Flag::Install => "--install",
            Flag::Data => "--data",
            Flag::Port => "--port",
            Flag::TokenFile => "--token-file",
            Flag::FilesRoot => "--files-root",
            Flag::FilesSharedRoot => "--files-shared-root",
            Flag::ReleaseVersion => "--release-version",
            Flag::ReleaseSha => "--release-sha",
            Flag::ReleaseChannel => "--release-channel",
            Flag::ConsoleUrl => CONSOLE_URL_FLAG,
            Flag::ConsoleToken => CONSOLE_TOKEN_FLAG,
            Flag::MeshBroker => MESH_BROKER_FLAG,
            Flag::MeshBrokers => MESH_BROKERS_FLAG,
            Flag::MeshRelay => MESH_RELAY_FLAG,
            Flag::MeshRelays => MESH_RELAYS_FLAG,
            Flag::MeshStun => MESH_STUN_FLAG,
            Flag::MeshBrokerPin => MESH_BROKER_PIN_FLAG,
            Flag::MeshBrokerPinNext => MESH_BROKER_PIN_NEXT_FLAG,
            Flag::MeshBrokerAllowInsecure => MESH_BROKER_ALLOW_INSECURE_FLAG,
            Flag::EntryBind => ENTRY_BIND_FLAG,
            Flag::EntryCert => ENTRY_CERT_FLAG,
            Flag::EntryKey => ENTRY_KEY_FLAG,
            Flag::EntryHost => ENTRY_HOST_FLAG,
            Flag::EntryTrustedProxy => ENTRY_TRUSTED_PROXY_FLAG,
            Flag::EntryPageDir => ENTRY_PAGE_DIR_FLAG,
            Flag::EntryControlPlane => ENTRY_CONTROL_PLANE_FLAG,
        }
    }
}

/// Fold a legacy single-endpoint member and its list member into the list the
/// mesh reads.
///
/// A legacy single endpoint is the one-element set: when both are present they
/// must name exactly that one endpoint, because a binary that only knows the
/// legacy member would otherwise talk to a different mesh than this one.
pub(super) fn reconcile_endpoints(
    legacy: Option<String>,
    list: Option<String>,
    list_option: &'static str,
) -> Result<Option<String>, ConfigError> {
    match (legacy, list) {
        (Some(one), Some(many)) => {
            let mut entries = many
                .split(',')
                .map(str::trim)
                .filter(|entry| !entry.is_empty());
            if entries.next() != Some(one.trim()) || entries.next().is_some() {
                return Err(ConfigError::Invalid {
                    option: list_option,
                    value: many,
                    expected: "the same single endpoint as the legacy member, or no legacy member",
                });
            }
            Ok(Some(many))
        }
        (Some(one), None) => Ok(Some(one)),
        (None, Some(many)) => Ok(Some(many)),
        (None, None) => Ok(None),
    }
}

fn parse_port(value: &OsString) -> Result<u16, ConfigError> {
    let text = value.to_str().ok_or_else(|| ConfigError::Invalid {
        option: "--port",
        value: value.to_string_lossy().into_owned(),
        expected: "a number between 0 and 65535",
    })?;
    text.parse::<u16>().map_err(|_| ConfigError::Invalid {
        option: "--port",
        value: text.to_owned(),
        expected: "a number between 0 and 65535",
    })
}

fn parse_socket_addr(value: &OsString, option: &'static str) -> Result<SocketAddr, ConfigError> {
    let text = value.to_str().ok_or_else(|| ConfigError::Invalid {
        option,
        value: value.to_string_lossy().into_owned(),
        expected: "an address:port, like 0.0.0.0:7738",
    })?;
    text.parse::<SocketAddr>()
        .map_err(|_| ConfigError::Invalid {
            option,
            value: text.to_owned(),
            expected: "an address:port, like 0.0.0.0:7738",
        })
}

fn parse_ip_addr(value: &OsString, option: &'static str) -> Result<IpAddr, ConfigError> {
    let text = value.to_str().ok_or_else(|| ConfigError::Invalid {
        option,
        value: value.to_string_lossy().into_owned(),
        expected: "an IP address",
    })?;
    text.parse::<IpAddr>().map_err(|_| ConfigError::Invalid {
        option,
        value: text.to_owned(),
        expected: "an IP address",
    })
}

fn text_value(value: &OsString, option: &'static str) -> Result<String, ConfigError> {
    value
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| ConfigError::Invalid {
            option,
            value: value.to_string_lossy().into_owned(),
            expected: "UTF-8 text",
        })
}

/// Parse a release channel by the two names the signed sidecar may carry.
///
/// The channel is part of the signed release identity, so an unknown spelling is a configuration
/// error naming the flag, not a value the document records and the update decision later trips on.
fn parse_channel(value: &OsString) -> Result<Channel, ConfigError> {
    let text = value.to_str().ok_or_else(|| ConfigError::Invalid {
        option: "--release-channel",
        value: value.to_string_lossy().into_owned(),
        expected: "stable or canary",
    })?;
    text.parse::<Channel>().map_err(|_| ConfigError::Invalid {
        option: "--release-channel",
        value: text.to_owned(),
        expected: "stable or canary",
    })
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

    #[test]
    fn all_nineteen_flags_are_parsed() {
        let pin = "ab".repeat(32);
        let pin_next = "cd".repeat(32);
        let config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--port",
                "18081",
                "--token-file",
                "/etc/summrise/token",
                "--files-root",
                "/srv/summrise/workspace",
                "--files-shared-root",
                "/srv/summrise/shared",
                "--release-version",
                "2.0.3",
                "--release-sha",
                "b1946ac92492d2347c6235b4d2611184",
                "--release-channel",
                "canary",
                MESH_BROKER_FLAG,
                "http://127.0.0.1:8080",
                MESH_BROKERS_FLAG,
                "http://127.0.0.1:8080",
                MESH_RELAY_FLAG,
                "127.0.0.1:9000",
                MESH_RELAYS_FLAG,
                "127.0.0.1:9000",
                MESH_STUN_FLAG,
                "203.0.113.10:3478",
                MESH_BROKER_PIN_FLAG,
                pin.as_str(),
                MESH_BROKER_PIN_NEXT_FLAG,
                pin_next.as_str(),
                MESH_BROKER_ALLOW_INSECURE_FLAG,
            ],
            &[],
        )
        .expect("a complete command line parses");

        assert_eq!(
            config,
            Config {
                install: PathBuf::from("/opt/summrise"),
                data: PathBuf::from("/var/lib/summrise"),
                port: 18_081,
                token_file: PathBuf::from("/etc/summrise/token"),
                files_root: PathBuf::from("/srv/summrise/workspace"),
                files_shared_root: Some(PathBuf::from("/srv/summrise/shared")),
                release_version: Some("2.0.3".to_owned()),
                release_sha: Some("b1946ac92492d2347c6235b4d2611184".to_owned()),
                release_channel: Some(Channel::Canary),
                supervised: false,
                console_url: None,
                console_token_file: None,
                console_allow_plaintext: false,
                mesh_broker: Some("http://127.0.0.1:8080".to_owned()),
                mesh_relay: Some("127.0.0.1:9000".to_owned()),
                mesh_stun: Some("203.0.113.10:3478".to_owned()),
                mesh_broker_pin: Some(pin),
                mesh_broker_pin_next: Some(pin_next),
                mesh_broker_allow_insecure: true,
                entry: crate::entry::EntryConfig::default(),
            }
        );
        assert_eq!(
            config.release(),
            Release {
                version: "2.0.3".to_owned(),
                sha256: "b1946ac92492d2347c6235b4d2611184".to_owned(),
                channel: "canary".to_owned(),
            }
        );
    }

    #[test]
    fn an_entry_host_is_normalized_to_lowercase() {
        let config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--entry-host",
                " Entry.Test ",
                "--entry-host",
                "second.test",
            ],
            &[],
        )
        .expect("the entry hosts parse");
        assert_eq!(
            config.entry.allowed_hosts,
            vec!["entry.test".to_owned(), "second.test".to_owned()],
            "a Host header is lowercase, so the allowlist is too"
        );
    }

    #[test]
    fn the_mesh_link_is_off_when_no_flag_names_a_broker() {
        let config = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[],
        )
        .expect("install and data are enough");

        assert_eq!(
            (config.mesh_broker, config.mesh_relay, config.mesh_stun),
            (None, None, None),
            "absent flags mean the mesh is not started, exactly as before it existed"
        );
    }

    #[test]
    fn the_mesh_facts_come_from_the_environment_too() {
        let config = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[
                ("SUMMRISE_MESH_BROKER", "http://10.0.0.5:8080"),
                ("SUMMRISE_MESH_RELAY", "10.0.0.5:9000"),
                ("SUMMRISE_MESH_STUN", "203.0.113.10:3478"),
            ],
        )
        .expect("the environment supplies both facts");

        assert_eq!(
            (
                config.mesh_broker.as_deref(),
                config.mesh_relay.as_deref(),
                config.mesh_stun.as_deref(),
            ),
            (
                Some("http://10.0.0.5:8080"),
                Some("10.0.0.5:9000"),
                Some("203.0.113.10:3478")
            )
        );
    }

    #[test]
    fn a_mesh_broker_without_a_relay_is_a_direct_only_mesh() {
        let config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                MESH_BROKER_FLAG,
                "http://127.0.0.1:8080",
            ],
            &[],
        )
        .expect("a broker alone is a complete mesh configuration");

        assert_eq!(config.mesh_broker.as_deref(), Some("http://127.0.0.1:8080"));
        assert_eq!(
            config.mesh_relay, None,
            "no relay means a connect that needs one is a typed failure, not a hang"
        );
    }

    #[test]
    fn a_mesh_relay_without_a_broker_is_refused() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                MESH_RELAY_FLAG,
                "127.0.0.1:9000",
            ],
            &[],
        )
        .expect_err("a relay with no rendezvous can never be reached");

        assert_eq!(
            error,
            ConfigError::Missing {
                option: MESH_BROKER_FLAG,
                env: "SUMMRISE_MESH_BROKER",
            },
            "the refusal names the flag that would make the relay usable"
        );
    }

    #[test]
    fn a_mesh_stun_without_a_broker_is_refused() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                MESH_STUN_FLAG,
                "203.0.113.10:3478",
            ],
            &[],
        )
        .expect_err("a reflection with nowhere to publish it is a half-fact");

        assert_eq!(
            error,
            ConfigError::Missing {
                option: MESH_BROKER_FLAG,
                env: "SUMMRISE_MESH_BROKER",
            },
            "the refusal names the flag that would make the reflector useful"
        );
    }

    #[test]
    fn the_broker_list_flag_is_a_set() {
        let config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                MESH_BROKERS_FLAG,
                "http://127.0.0.1:8080,http://10.0.0.5:8080",
            ],
            &[],
        )
        .expect("a broker list is a mesh configuration");

        assert_eq!(
            config.mesh_broker.as_deref(),
            Some("http://127.0.0.1:8080,http://10.0.0.5:8080"),
            "the list is carried whole to the mesh, which is the one owner of its grammar"
        );
    }

    #[test]
    fn the_legacy_and_new_config_members_that_disagree_are_refused() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                MESH_BROKER_FLAG,
                "http://127.0.0.1:8080",
                MESH_BROKERS_FLAG,
                "http://127.0.0.1:8080,http://127.0.0.2:8080",
            ],
            &[],
        )
        .expect_err("an old binary would see one broker, a new one two");
        assert!(
            matches!(
                error,
                ConfigError::Invalid {
                    option: MESH_BROKERS_FLAG,
                    ..
                }
            ),
            "the refusal names the list flag: {error:?}"
        );
    }

    #[test]
    fn a_relay_list_without_a_broker_is_refused() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                MESH_RELAYS_FLAG,
                "127.0.0.1:9000,127.0.0.1:9001",
            ],
            &[],
        )
        .expect_err("relays with no rendezvous can never be reached");

        assert_eq!(
            error,
            ConfigError::Missing {
                option: MESH_BROKER_FLAG,
                env: "SUMMRISE_MESH_BROKER",
            },
            "the refusal names the flag that would make the relays usable"
        );
    }

    #[test]
    fn the_release_facts_fall_back_to_the_crate_version_for_a_standalone_start() {
        let config = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[],
        )
        .expect("install and data are enough");

        assert_eq!(config.release_version, None);
        assert_eq!(config.release_sha, None);
        assert_eq!(config.release_channel, None);
        assert_eq!(
            config.release(),
            Release {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                sha256: String::new(),
                channel: "stable".to_owned(),
            },
            "a development start claims no verified digest and follows stable"
        );
    }

    #[test]
    fn the_launcher_passes_the_release_channel_the_sidecar_names() {
        let config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--release-channel",
                "canary",
            ],
            &[],
        )
        .expect("the channel flag parses");

        assert_eq!(
            config.release_channel,
            Some(summrise_release::Channel::Canary)
        );
        assert_eq!(
            config.release().channel,
            "canary",
            "the release facts report the channel the launcher booted the sidecar for"
        );
    }

    #[test]
    fn an_unknown_release_channel_is_refused_by_name() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--release-channel",
                "beta",
            ],
            &[],
        )
        .expect_err("an unknown channel is not one this build follows");

        assert!(
            matches!(
                error,
                ConfigError::Invalid {
                    option: "--release-channel",
                    ..
                }
            ),
            "the refusal names the flag: {error}"
        );
    }

    #[test]
    fn the_port_and_token_file_default_from_the_data_directory() {
        let config = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[],
        )
        .expect("install and data are enough");

        assert_eq!(config.port, DEFAULT_PORT);
        assert_eq!(config.port, 7_737);
        assert_eq!(
            config.token_file,
            PathBuf::from("/var/lib/summrise/token"),
            "the launcher does not pass --token-file, so it must default under <data>"
        );
        assert_eq!(
            config.files_root,
            PathBuf::from("/var/lib/summrise/workspace"),
            "the capability's sandbox roots under <data> unless the operator moves it"
        );
    }

    #[test]
    fn the_files_root_flag_and_environment_are_read() {
        let from_flag = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--files-root",
                "/srv/flag",
            ],
            &[],
        )
        .expect("the flag parses");
        assert_eq!(from_flag.files_root, PathBuf::from("/srv/flag"));

        let from_env = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[("SUMMRISE_FILES_ROOT", "/srv/env")],
        )
        .expect("the environment parses");
        assert_eq!(from_env.files_root, PathBuf::from("/srv/env"));
    }

    #[test]
    fn the_environment_supplies_every_fact() {
        let config = parse(
            &[],
            &[
                ("SUMMRISE_INSTALL", "/opt/summrise"),
                ("SUMMRISE_DATA", "/var/lib/summrise"),
                ("SUMMRISE_PORT", "18082"),
                ("SUMMRISE_TOKEN_FILE", "/etc/summrise/token"),
                ("SUMMRISE_FILES_ROOT", "/srv/summrise/workspace"),
            ],
        )
        .expect("the environment can configure every field");

        assert_eq!(
            config,
            Config {
                install: PathBuf::from("/opt/summrise"),
                data: PathBuf::from("/var/lib/summrise"),
                port: 18_082,
                token_file: PathBuf::from("/etc/summrise/token"),
                files_root: PathBuf::from("/srv/summrise/workspace"),
                files_shared_root: None,
                release_version: None,
                release_sha: None,
                release_channel: None,
                supervised: false,
                console_url: None,
                console_token_file: None,
                console_allow_plaintext: false,
                mesh_broker: None,
                mesh_relay: None,
                mesh_stun: None,
                mesh_broker_pin: None,
                mesh_broker_pin_next: None,
                mesh_broker_allow_insecure: false,
                entry: crate::entry::EntryConfig::default(),
            }
        );
    }

    #[test]
    fn a_flag_wins_over_the_environment() {
        let config = parse(
            &[
                "--install",
                "/flag/install",
                "--port",
                "19000",
                "--files-root",
                "/flag/files",
            ],
            &[
                ("SUMMRISE_INSTALL", "/env/install"),
                ("SUMMRISE_DATA", "/env/data"),
                ("SUMMRISE_PORT", "18082"),
                ("SUMMRISE_FILES_ROOT", "/env/files"),
            ],
        )
        .expect("the command line parses");

        assert_eq!(config.install, PathBuf::from("/flag/install"));
        assert_eq!(config.data, PathBuf::from("/env/data"));
        assert_eq!(config.port, 19_000);
        assert_eq!(config.files_root, PathBuf::from("/flag/files"));
    }

    #[test]
    fn the_launcher_marks_its_child_as_supervised() {
        let args = [
            "--install",
            "/opt/summrise",
            "--data",
            "/var/lib/summrise",
            "--port",
            "18081",
            "--token-file",
            "/etc/summrise/token",
            "--files-root",
            "/srv/summrise/workspace",
        ];
        let plain = parse(&args, &[]).expect("the command line parses");
        assert!(
            !plain.supervised,
            "a hand-started process is not supervised"
        );

        let marked =
            parse(&args, &[("SUMMRISE_SUPERVISED", "1")]).expect("the launcher's mark parses");
        assert!(
            marked.supervised,
            "the launcher's child knows it is supervised"
        );

        let other = parse(&args, &[("SUMMRISE_SUPERVISED", "0")]).expect("any other value parses");
        assert!(!other.supervised, "only 1 is the mark");
    }

    #[test]
    fn the_console_link_is_off_unless_both_flags_are_given() {
        let off = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[],
        )
        .expect("the console is optional");
        assert_eq!(off.console_url, None);
        assert_eq!(off.console_token_file, None);

        let on = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--console-url",
                "https://console.example.test",
                "--console-token-file",
                "/etc/summrise/console.json",
            ],
            &[],
        )
        .expect("both console facts parse");
        assert_eq!(
            on.console_url.as_deref(),
            Some("https://console.example.test")
        );
        assert_eq!(
            on.console_token_file,
            Some(PathBuf::from("/etc/summrise/console.json"))
        );

        let url_only = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--console-url",
                "https://console.example.test",
            ],
            &[],
        )
        .expect_err("a URL without a token would connect and be refused");
        assert_eq!(
            url_only,
            ConfigError::Missing {
                option: "--console-token-file",
                env: "SUMMRISE_CONSOLE_TOKEN_FILE",
            }
        );
    }

    #[test]
    fn a_missing_install_is_a_typed_error_not_a_panic() {
        let error = parse(&["--data", "/var/lib/summrise"], &[]).expect_err("install is required");

        assert_eq!(
            error,
            ConfigError::Missing {
                option: "--install",
                env: "SUMMRISE_INSTALL",
            }
        );
    }

    #[test]
    fn a_missing_data_directory_is_a_typed_error_not_a_panic() {
        let error = parse(&["--install", "/opt/summrise"], &[]).expect_err("data is required");

        assert_eq!(
            error,
            ConfigError::Missing {
                option: "--data",
                env: "SUMMRISE_DATA",
            }
        );
    }

    #[test]
    fn an_invalid_port_is_a_typed_error() {
        for value in ["not-a-port", "70000", "-1", ""] {
            let error = parse(
                &[
                    "--install",
                    "/opt/summrise",
                    "--data",
                    "/var/lib/summrise",
                    "--port",
                    value,
                ],
                &[],
            )
            .expect_err("that is not a port");

            assert!(
                matches!(
                    error,
                    ConfigError::Invalid {
                        option: "--port",
                        ..
                    }
                ),
                "'{value}' must name the port flag: {error:?}"
            );
        }

        let error = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[("SUMMRISE_PORT", "eighty")],
        )
        .expect_err("the environment port is read with the same rule");

        assert!(
            matches!(
                error,
                ConfigError::Invalid {
                    option: "--port",
                    ..
                }
            ),
            "an environment port fails the same way: {error:?}"
        );
    }

    #[test]
    fn an_unknown_argument_is_refused_by_name() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--verbose",
            ],
            &[],
        )
        .expect_err("--verbose is not a flag");

        assert_eq!(error, ConfigError::UnknownArgument("--verbose".to_owned()));
    }

    #[test]
    fn a_flag_without_a_value_is_refused_by_name() {
        let error = parse(&["--install"], &[]).expect_err("--install needs a value");

        assert_eq!(error, ConfigError::MissingValue("--install"));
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

    /// The entry door's flags parse into the entry facts, one flag per fact.
    #[test]
    fn the_entry_flags_parse_into_the_entry_config() {
        let config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                ENTRY_BIND_FLAG,
                "127.0.0.1:7738",
                ENTRY_CERT_FLAG,
                "/etc/summrise/leaf.pem",
                ENTRY_KEY_FLAG,
                "/etc/summrise/leaf-key.pem",
                ENTRY_HOST_FLAG,
                "9vh.summrise.internal",
                ENTRY_HOST_FLAG,
                "summrise.internal",
                ENTRY_TRUSTED_PROXY_FLAG,
                "100.85.163.159",
                ENTRY_PAGE_DIR_FLAG,
                "/srv/page",
            ],
            &[],
        )
        .expect("the flags parse");
        assert_eq!(
            config.entry.public_bind,
            Some("127.0.0.1:7738".parse().expect("an address"))
        );
        assert_eq!(
            config.entry.tls_cert_file,
            Some(PathBuf::from("/etc/summrise/leaf.pem"))
        );
        assert_eq!(
            config.entry.tls_key_file,
            Some(PathBuf::from("/etc/summrise/leaf-key.pem"))
        );
        assert_eq!(
            config.entry.allowed_hosts,
            vec![
                "9vh.summrise.internal".to_owned(),
                "summrise.internal".to_owned()
            ]
        );
        assert_eq!(
            config.entry.trusted_proxy,
            Some("100.85.163.159".parse().expect("an address"))
        );
        assert_eq!(config.entry.page_dir, Some(PathBuf::from("/srv/page")));
    }

    /// A bad entry address is refused by name, like every other typed flag value.
    #[test]
    fn an_invalid_entry_bind_is_a_typed_error() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                ENTRY_BIND_FLAG,
                "not-an-address",
            ],
            &[],
        )
        .expect_err("not an address");
        assert!(
            matches!(&error, ConfigError::Invalid { option, .. } if *option == ENTRY_BIND_FLAG),
            "{error:?}"
        );
    }
}
