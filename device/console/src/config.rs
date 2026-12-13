//! Command line and startup configuration.
//!
//! The console has exactly three facts to be told: where the operator's secret is, where the grant
//! signing key is, and where the registry lives. A missing secret file is a startup error naming the
//! flag that named it, because a console that starts without a usable credential fails open in a way
//! nobody notices until the first request.

use std::fmt;
use std::fs;
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;
use summrise_protocol::{ServiceUri, UriScheme};

use crate::hex;

/// The flag holding the operator's 32-byte token.
pub const OPERATOR_TOKEN_FLAG: &str = "--operator-token-file";
/// The flag holding the grant key's 32-byte Ed25519 seed.
pub const GRANT_KEY_FLAG: &str = "--grant-key-file";
/// The flag holding the epoch subkey's 32-byte Ed25519 seed.
pub const SUBKEY_KEY_FLAG: &str = "--subkey-key-file";
/// The flag holding the root-signed epoch subkey certificate (JSON).
pub const SUBKEY_CERTIFICATE_FLAG: &str = "--subkey-certificate-file";
/// The flag naming the lowest epoch subkey this console still mints from (revocation floor).
pub const SUBKEY_MIN_EPOCH_FLAG: &str = "--subkey-min-epoch";
/// The flag naming the directory whose `devices.json` is the registry.
pub const DATA_FLAG: &str = "--data";
/// The flag naming the address to listen on.
pub const BIND_FLAG: &str = "--bind";
/// The flag naming the label this console reports on `/health`.
pub const VERSION_FLAG: &str = "--version";

/// The version this console was BUILT as.
///
/// `--version` used to be the only source, and it was written by hand into a launcher script — which
/// drifted: the page said 0.3.17 for a day after 0.3.18 shipped. The build knows the answer, so the
/// release passes it in and the flag stays only as an override for a hand-run build.
pub fn default_version() -> String {
    include_str!(concat!(env!("OUT_DIR"), "/version.txt"))
        .trim()
        .to_owned()
}
/// The flag naming the team's pinned certificate set, which turns on Access trust.
pub const ACCESS_JWKS_FLAG: &str = "--access-jwks";
/// The flag naming the Access application's audience tag.
pub const ACCESS_AUD_FLAG: &str = "--access-aud";
/// The flag naming the Access team's issuer.
pub const ACCESS_ISSUER_FLAG: &str = "--access-issuer";
/// The flag naming the listening port.
pub const PORT_FLAG: &str = "--port";

/// Whether the console serves entry-door frames on its device channels (C3-3). Off by default:
/// a console that was never told an entry exists refuses those frames like any unknown frame.
pub const ENTRY_LISTENER_FLAG: &str = "--entry-listener";

/// The flag naming the mesh broker this console asks about a device.
///
/// Optional: without it the console has no mesh view and every readiness question answers "not
/// configured". The broker is contacted for a readiness answer, never for operator traffic.
pub const MESH_BROKER_FLAG: &str = "--mesh-broker";

/// The flag naming the broker's pinned Ed25519 public key (64 hex characters).
pub const MESH_BROKER_PIN_FLAG: &str = "--mesh-broker-pin";

/// The flag naming the broker's next pin, trusted during a rotation.
pub const MESH_BROKER_PIN_NEXT_FLAG: &str = "--mesh-broker-pin-next";

/// The flag explicitly allowing plaintext HTTP to a non-local broker.
pub const MESH_BROKER_ALLOW_INSECURE_FLAG: &str = "--mesh-broker-allow-insecure";

/// The flag naming the reverse proxy whose `X-Forwarded-User` this console believes.
///
/// Optional, and off by default. When set, a request whose peer address is exactly this proxy is the
/// operator the header names — the fact that lets a tailnet-only deployment open straight into the
/// page instead of asking for a 64-character secret. Every other peer is still asked for the token:
/// the header is a claim, and only the configured address may make it.
pub const TRUSTED_PROXY_FLAG: &str = "--trusted-proxy";

/// Whether an authenticated operator may take the unredacted `/ops` view. On by default; the
/// redacted read is always available.
pub const OPS_VIEW_FLAG: &str = "--ops-view";

/// Whether an authenticated operator may take over a device from `/ops`. Off by default.
pub const OPS_TAKEOVER_FLAG: &str = "--ops-takeover";
/// The flag naming the one upstream the frame relay may dial.
///
/// Optional. Without it the console relays no frames: the `/ops/frames` WebSocket upgrade fails
/// closed instead of dialing something a request named. The value is a `ws://` or `wss://` URL and is
/// the allowlist: nothing a client sends can replace it.
pub const OPS_FRAME_UPSTREAM_FLAG: &str = "--ops-frame-upstream";

/// The flag naming the private file holding the device capability token for that upstream.
///
/// Required with [`OPS_FRAME_UPSTREAM_FLAG`] and meaningless without it. A file rather than a value
/// because it is a credential: command lines are visible to every process on the host.
pub const OPS_DEVICE_TOKEN_FLAG: &str = "--ops-device-token-file";

/// The flag naming the device a per-attempt frame grant is signed for.
///
/// The preferred credential: the console signs a short-lived, frames-only grant with the grant key
/// the device already pins, instead of presenting this boot's broad panel token. Required with
/// [`OPS_FRAME_UPSTREAM_FLAG`] unless the legacy [`OPS_DEVICE_TOKEN_FLAG`] is given, and mutually
/// exclusive with it. The value is the device id: 64 lowercase hex characters.
pub const OPS_FRAME_DEVICE_FLAG: &str = "--ops-frame-device";

/// The port the console serves on when `--port` is not given.
pub const DEFAULT_PORT: u16 = 18_082;

/// The address the console binds when `--bind` is not given: loopback, so an operator has to ask
/// for the network explicitly. The TLS-terminator deployment passes `--bind 0.0.0.0`.
pub const DEFAULT_BIND: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// Everything the service needs to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The file holding the operator token: 64 hex characters.
    pub operator_token_file: PathBuf,
    /// The file holding the grant key's 32-byte Ed25519 seed, mode 0600.
    pub grant_key_file: PathBuf,
    /// The deployment's epoch subkey, when the console mints with one instead of the root.
    ///
    /// `None` is the root path, unchanged: no certificate is carried and the grant key signs.
    pub subkey: Option<SubkeyConfig>,
    /// The data directory; `<data>/devices.json` is the device registry.
    pub data: PathBuf,
    /// The address to listen on. Loopback unless the operator names another with `--bind`.
    pub bind: IpAddr,
    /// The TCP port to listen on.
    pub port: u16,
    /// When set, a Cloudflare Access JWT is accepted as the operator: the page skips the token box.
    pub access: Option<AccessConfig>,
    /// The reverse proxy allowed to name the operator, as its exact peer address.
    ///
    /// `None` means no header is believed, and the operator token stays the only way in.
    pub trusted_proxy: Option<IpAddr>,
    /// The mesh broker this console asks about a device, as a canonical `http://host:port`.
    ///
    /// `None` means the console has no mesh view at all; the readiness route reports that rather than
    /// pretending the mesh is down.
    pub mesh_broker: Option<String>,
    /// What this console trusts about the broker: its pins and the insecure opt-in.
    ///
    /// The readiness route dials the broker with exactly this trust, so the pin is validated once
    /// at startup and never re-interpreted per request.
    pub mesh_broker_trust: summrise_mesh::BrokerTrust,
    /// What an authenticated operator may do in `/ops`. A request header never widens it.
    pub ops_policy: OpsPolicy,
    /// The one upstream the frame relay may dial, validated at startup.
    ///
    /// `None` means the console relays no frames. This is the only URL the feed can ever dial; a
    /// request naming another (or even this one) is refused, never used.
    pub ops_frame_upstream: Option<String>,
    /// The private file holding the device capability token for that upstream.
    ///
    /// Set exactly when [`Config::ops_frame_upstream`] is; read once at startup and never echoed.
    pub ops_device_token_file: Option<PathBuf>,
    /// The device id a per-attempt frame grant names, when the console signs instead of presenting
    /// the device token. Exactly one of this and [`Config::ops_device_token_file`] is set with an
    /// upstream.
    pub ops_frame_device: Option<String>,
    /// The build label this console reports on `/health`.
    ///
    /// A console is deployed by replacing a binary, so "which build is running?" used to be
    /// unanswerable without a file's timestamp. The deploy passes the label; a bare start reports the
    /// crate version, which is honest about being a development build.
    pub version: String,
    /// Whether the entry-door dispatch is served on device channels. Off by default.
    pub entry_listener: bool,
}

/// The epoch subkey a console mints with: where its seed and certificate live, and the
/// revocation floor the certificate is checked against.
///
/// All three are one deployment fact. The pair of files is required together (a half pair
/// refuses startup), and the floor applies only when they are set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubkeyConfig {
    /// The file holding the subkey's 32-byte Ed25519 seed, mode 0600.
    pub key_file: PathBuf,
    /// The file holding the root-signed [`summrise_protocol::SubkeyCertificate`] JSON.
    pub certificate_file: PathBuf,
    /// The lowest epoch this deployment still accepts (revocation floor).
    pub min_epoch: u64,
}

/// The three facts that make an Access JWT trustworthy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessConfig {
    /// The team's certificate set (JWKS), pinned in a file.
    pub jwks: PathBuf,
    /// The Access application's audience tag.
    pub audience: String,
    /// The team's issuer URL.
    pub issuer: String,
}

/// What an authenticated operator may do in the `/ops` namespace.
///
/// The policy is the server's, never the request's: the `x-summrise-ops-*` headers are believed only
/// from a configured [`TRUSTED_PROXY_FLAG`] peer. The redacted read is always available; `view` adds
/// the unredacted read and `takeover` the takeover action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpsPolicy {
    /// The unredacted view grant (`ops:view`). Off leaves only the redacted read.
    pub view: bool,
    /// The takeover grant (`ops:takeover`). Off by default, even when `view` is on.
    pub takeover: bool,
}

impl Default for OpsPolicy {
    fn default() -> Self {
        Self {
            view: true,
            takeover: false,
        }
    }
}

/// Why a command line could not produce a [`Config`].
///
/// Every variant is data, not a sentence: the entry point prints it, and tests match the flag
/// spelling rather than English.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// A required flag was not given.
    Missing(&'static str),
    /// A flag had no value after it.
    MissingValue(&'static str),
    /// A value was given but is not the type the flag needs.
    Invalid {
        /// The flag's spelling.
        option: &'static str,
        /// The value as given. None of these flags is a secret; the secret files hold theirs.
        value: String,
        /// What the flag would have accepted.
        expected: &'static str,
    },
    /// An argument that is not one of the flags.
    UnknownArgument(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Missing(option) => write!(f, "missing {option}"),
            ConfigError::MissingValue(option) => write!(f, "{option} needs a value"),
            ConfigError::Invalid {
                option,
                value,
                expected,
            } => write!(f, "{option} expects {expected}, got '{value}'"),
            ConfigError::UnknownArgument(argument) => write!(f, "unknown argument '{argument}'"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Build the configuration from the process command line.
    pub fn from_args() -> Result<Config, ConfigError> {
        Config::parse(std::env::args_os().skip(1))
    }

    /// The testable half of [`Config::from_args`]: an argument list.
    pub fn parse<I>(args: I) -> Result<Config, ConfigError>
    where
        I: IntoIterator<Item = std::ffi::OsString>,
    {
        let mut operator_token_file = None;
        let mut grant_key_file = None;
        let mut subkey_key_file = None;
        let mut subkey_certificate_file = None;
        let mut subkey_min_epoch = None;
        let mut data = None;
        let mut bind = None;
        let mut port = None;
        let mut version = None;
        let mut access_jwks = None;
        let mut access_aud = None;
        let mut access_iss = None;
        let mut mesh_broker = None;
        let mut mesh_broker_pin = None;
        let mut mesh_broker_pin_next = None;
        let mut mesh_broker_allow_insecure = false;
        let mut trusted_proxy = None;
        let mut ops_view = None;
        let mut ops_takeover = None;
        let mut ops_frame_upstream = None;
        let mut ops_device_token_file = None;
        let mut ops_frame_device = None;
        let mut entry_listener = None;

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
                Flag::OperatorToken => operator_token_file = Some(PathBuf::from(value)),
                Flag::GrantKey => grant_key_file = Some(PathBuf::from(value)),
                Flag::SubkeyKey => subkey_key_file = Some(PathBuf::from(value)),
                Flag::SubkeyCertificate => subkey_certificate_file = Some(PathBuf::from(value)),
                Flag::SubkeyMinEpoch => {
                    let text = value.to_string_lossy();
                    subkey_min_epoch =
                        Some(text.parse::<u64>().map_err(|_| ConfigError::Invalid {
                            option: SUBKEY_MIN_EPOCH_FLAG,
                            value: text.into_owned(),
                            expected: "a non-negative integer epoch",
                        })?);
                }
                Flag::Data => data = Some(PathBuf::from(value)),
                Flag::Bind => {
                    let text = value.to_string_lossy();
                    bind = Some(text.parse::<IpAddr>().map_err(|_| ConfigError::Invalid {
                        option: BIND_FLAG,
                        value: text.into_owned(),
                        expected: "an IP address (127.0.0.1, 0.0.0.0, ::1, ...)",
                    })?);
                }
                Flag::Version => version = Some(value.to_string_lossy().into_owned()),
                Flag::AccessJwks => access_jwks = Some(PathBuf::from(value)),
                Flag::AccessAud => access_aud = Some(value.to_string_lossy().into_owned()),
                Flag::AccessIssuer => access_iss = Some(value.to_string_lossy().into_owned()),
                Flag::MeshBroker => mesh_broker = Some(value.to_string_lossy().into_owned()),
                Flag::MeshBrokerPin => mesh_broker_pin = Some(value.to_string_lossy().into_owned()),
                Flag::MeshBrokerPinNext => {
                    mesh_broker_pin_next = Some(value.to_string_lossy().into_owned())
                }
                Flag::MeshBrokerAllowInsecure => unreachable!("handled before the value is read"),
                Flag::OpsView => ops_view = Some(parse_switch(OPS_VIEW_FLAG, &value)?),
                Flag::OpsTakeover => ops_takeover = Some(parse_switch(OPS_TAKEOVER_FLAG, &value)?),
                Flag::EntryListener => {
                    entry_listener = Some(parse_switch(ENTRY_LISTENER_FLAG, &value)?)
                }
                Flag::OpsFrameUpstream => {
                    let text = value.to_string_lossy().into_owned();
                    ops_frame_upstream =
                        Some(validate_frame_upstream(&text).map_err(|_| ConfigError::Invalid {
                            option: OPS_FRAME_UPSTREAM_FLAG,
                            value: text,
                            expected: "a ws:// or wss:// URL with a host, such as ws://127.0.0.1:7738/ops/frames",
                        })?);
                }
                Flag::OpsDeviceToken => ops_device_token_file = Some(PathBuf::from(value)),
                Flag::OpsFrameDevice => {
                    let text = value.to_string_lossy().into_owned();
                    panel_device(&text).map_err(|error| ConfigError::Invalid {
                        option: OPS_FRAME_DEVICE_FLAG,
                        value: text.clone(),
                        expected: error.expected(),
                    })?;
                    ops_frame_device = Some(text);
                }
                Flag::TrustedProxy => {
                    let text = value.to_string_lossy();
                    let address = text.parse::<IpAddr>().map_err(|_| ConfigError::Invalid {
                        option: TRUSTED_PROXY_FLAG,
                        value: text.clone().into_owned(),
                        expected: "the proxy's IP address (for example 100.85.163.159)",
                    })?;
                    // A wildcard would mean "believe any peer that can connect", which is the token
                    // bypass this flag exists to avoid. Name the proxy, not the network it lives on.
                    if address.is_unspecified() {
                        return Err(ConfigError::Invalid {
                            option: TRUSTED_PROXY_FLAG,
                            value: text.into_owned(),
                            expected: "one proxy address, not a wildcard",
                        });
                    }
                    trusted_proxy = Some(address);
                }
                Flag::Port => {
                    let text = value.to_string_lossy();
                    port = Some(text.parse::<u16>().map_err(|_| ConfigError::Invalid {
                        option: PORT_FLAG,
                        value: text.into_owned(),
                        expected: "a TCP port (0..=65535)",
                    })?);
                }
            }
        }

        // A half-configured frame relay is a startup error, not a runtime surprise: an upstream
        // without its credential can never attach, and a credential without an upstream is a
        // secret the operator thinks is in use when it is not. Two credentials at once would make
        // which one is on the wire an accident, so one path is always chosen explicitly.
        if ops_device_token_file.is_some() && ops_frame_device.is_some() {
            return Err(ConfigError::Invalid {
                option: OPS_FRAME_DEVICE_FLAG,
                value: ops_frame_device.clone().unwrap_or_default(),
                expected: "one credential: --ops-frame-device or --ops-device-token-file, not both",
            });
        }
        match (&ops_frame_upstream, &ops_device_token_file, &ops_frame_device) {
            (None, None, None) => {}
            (None, _, _) => return Err(ConfigError::Missing(OPS_FRAME_UPSTREAM_FLAG)),
            (Some(_), None, None) => {
                return Err(ConfigError::Invalid {
                    option: OPS_FRAME_UPSTREAM_FLAG,
                    value: ops_frame_upstream.clone().unwrap_or_default(),
                    expected: "a frame credential: --ops-frame-device <device id> or --ops-device-token-file <file>",
                })
            }
            _ => {}
        }

        let mesh_broker_trust = summrise_mesh::BrokerTrust::from_hex(
            mesh_broker_pin.as_deref(),
            mesh_broker_pin_next.as_deref(),
            mesh_broker_allow_insecure,
        )
        .map_err(|_| ConfigError::Invalid {
            option: if mesh_broker_pin.is_none() {
                MESH_BROKER_PIN_NEXT_FLAG
            } else {
                MESH_BROKER_PIN_FLAG
            },
            value: mesh_broker_pin
                .clone()
                .or_else(|| mesh_broker_pin_next.clone())
                .unwrap_or_default(),
            expected: "64 hex characters naming an Ed25519 public key; at most two distinct pins; a next pin needs a primary",
        })?;

        // The subkey files are one deployment fact: both or neither, and the floor only with
        // them. A half pair is a named error, never a silently ignored flag.
        let subkey = match (subkey_key_file, subkey_certificate_file) {
            (None, None) => {
                if let Some(epoch) = subkey_min_epoch {
                    return Err(ConfigError::Invalid {
                        option: SUBKEY_MIN_EPOCH_FLAG,
                        value: epoch.to_string(),
                        expected:
                            "a floor only with --subkey-key-file and --subkey-certificate-file",
                    });
                }
                None
            }
            (Some(key_file), Some(certificate_file)) => Some(SubkeyConfig {
                key_file,
                certificate_file,
                min_epoch: subkey_min_epoch.unwrap_or(0),
            }),
            (Some(_), None) => return Err(ConfigError::Missing(SUBKEY_CERTIFICATE_FLAG)),
            (None, Some(_)) => return Err(ConfigError::Missing(SUBKEY_KEY_FLAG)),
        };
        Ok(Config {
            operator_token_file: operator_token_file
                .ok_or(ConfigError::Missing(OPERATOR_TOKEN_FLAG))?,
            grant_key_file: grant_key_file.ok_or(ConfigError::Missing(GRANT_KEY_FLAG))?,
            subkey,
            data: data.ok_or(ConfigError::Missing(DATA_FLAG))?,
            bind: bind.unwrap_or(DEFAULT_BIND),
            port: port.unwrap_or(DEFAULT_PORT),
            version: version.unwrap_or_else(default_version),
            entry_listener: entry_listener.unwrap_or(false),
            trusted_proxy,
            ops_policy: OpsPolicy {
                view: ops_view.unwrap_or(true),
                takeover: ops_takeover.unwrap_or(false),
            },
            mesh_broker: match mesh_broker {
                Some(value) => {
                    match summrise_mesh::BrokerEndpoint::parse_trusted(&value, &mesh_broker_trust) {
                        // Store the origin the lookup will use: validated once, at startup, so a request
                        // never interprets the operator's spelling again. The pin is carried by the
                        // endpoint type; using it on the wire is C2-2.
                        Ok(endpoint) => {
                            Some(endpoint.origin.to_string().trim_end_matches('/').to_owned())
                        }
                        Err(_) => {
                            return Err(ConfigError::Invalid {
                                option: MESH_BROKER_FLAG,
                                value,
                                expected:
                                    "an http(s) origin such as http://127.0.0.1:8080, with a \
                                       pin on https (a #pin= fragment or the pin flags) and a \
                                       loopback/private plaintext host",
                            });
                        }
                    }
                }
                None => {
                    if !mesh_broker_trust.pins().is_empty() || mesh_broker_allow_insecure {
                        return Err(ConfigError::Missing(MESH_BROKER_FLAG));
                    }
                    None
                }
            },
            mesh_broker_trust,
            ops_frame_upstream,
            ops_device_token_file,
            ops_frame_device,
            access: match (access_jwks, access_aud, access_iss) {
                (None, None, None) => None,
                (Some(jwks), Some(audience), Some(issuer)) => Some(AccessConfig {
                    jwks,
                    audience,
                    issuer,
                }),
                _ => {
                    return Err(ConfigError::Missing(ACCESS_JWKS_FLAG));
                }
            },
        })
    }
}

enum Flag {
    AccessJwks,
    AccessAud,
    AccessIssuer,
    Version,
    OperatorToken,
    GrantKey,
    SubkeyKey,
    SubkeyCertificate,
    SubkeyMinEpoch,
    Data,
    Bind,
    Port,
    MeshBroker,
    MeshBrokerPin,
    MeshBrokerPinNext,
    MeshBrokerAllowInsecure,
    TrustedProxy,
    OpsView,
    OpsTakeover,
    OpsFrameUpstream,
    OpsDeviceToken,
    OpsFrameDevice,
    EntryListener,
}

impl Flag {
    fn parse(argument: &str) -> Option<Flag> {
        match argument {
            ACCESS_JWKS_FLAG => Some(Flag::AccessJwks),
            ACCESS_AUD_FLAG => Some(Flag::AccessAud),
            ACCESS_ISSUER_FLAG => Some(Flag::AccessIssuer),
            VERSION_FLAG => Some(Flag::Version),
            OPERATOR_TOKEN_FLAG => Some(Flag::OperatorToken),
            GRANT_KEY_FLAG => Some(Flag::GrantKey),
            SUBKEY_KEY_FLAG => Some(Flag::SubkeyKey),
            SUBKEY_CERTIFICATE_FLAG => Some(Flag::SubkeyCertificate),
            SUBKEY_MIN_EPOCH_FLAG => Some(Flag::SubkeyMinEpoch),
            DATA_FLAG => Some(Flag::Data),
            BIND_FLAG => Some(Flag::Bind),
            PORT_FLAG => Some(Flag::Port),
            MESH_BROKER_FLAG => Some(Flag::MeshBroker),
            MESH_BROKER_PIN_FLAG => Some(Flag::MeshBrokerPin),
            MESH_BROKER_PIN_NEXT_FLAG => Some(Flag::MeshBrokerPinNext),
            MESH_BROKER_ALLOW_INSECURE_FLAG => Some(Flag::MeshBrokerAllowInsecure),
            TRUSTED_PROXY_FLAG => Some(Flag::TrustedProxy),
            OPS_VIEW_FLAG => Some(Flag::OpsView),
            OPS_TAKEOVER_FLAG => Some(Flag::OpsTakeover),
            ENTRY_LISTENER_FLAG => Some(Flag::EntryListener),
            OPS_FRAME_UPSTREAM_FLAG => Some(Flag::OpsFrameUpstream),
            OPS_DEVICE_TOKEN_FLAG => Some(Flag::OpsDeviceToken),
            OPS_FRAME_DEVICE_FLAG => Some(Flag::OpsFrameDevice),
            _ => None,
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Flag::OperatorToken => OPERATOR_TOKEN_FLAG,
            Flag::GrantKey => GRANT_KEY_FLAG,
            Flag::SubkeyKey => SUBKEY_KEY_FLAG,
            Flag::SubkeyCertificate => SUBKEY_CERTIFICATE_FLAG,
            Flag::SubkeyMinEpoch => SUBKEY_MIN_EPOCH_FLAG,
            Flag::Data => DATA_FLAG,
            Flag::Bind => BIND_FLAG,
            Flag::Port => PORT_FLAG,
            Flag::Version => VERSION_FLAG,
            Flag::AccessJwks => ACCESS_JWKS_FLAG,
            Flag::AccessAud => ACCESS_AUD_FLAG,
            Flag::AccessIssuer => ACCESS_ISSUER_FLAG,
            Flag::MeshBroker => MESH_BROKER_FLAG,
            Flag::MeshBrokerPin => MESH_BROKER_PIN_FLAG,
            Flag::MeshBrokerPinNext => MESH_BROKER_PIN_NEXT_FLAG,
            Flag::MeshBrokerAllowInsecure => MESH_BROKER_ALLOW_INSECURE_FLAG,
            Flag::TrustedProxy => TRUSTED_PROXY_FLAG,
            Flag::OpsView => OPS_VIEW_FLAG,
            Flag::OpsTakeover => OPS_TAKEOVER_FLAG,
            Flag::EntryListener => ENTRY_LISTENER_FLAG,
            Flag::OpsFrameUpstream => OPS_FRAME_UPSTREAM_FLAG,
            Flag::OpsDeviceToken => OPS_DEVICE_TOKEN_FLAG,
            Flag::OpsFrameDevice => OPS_FRAME_DEVICE_FLAG,
        }
    }
}

/// Parse an on/off switch. A switch is never guessed: anything but the four spellings is an error.
fn parse_switch(option: &'static str, value: &std::ffi::OsStr) -> Result<bool, ConfigError> {
    match value.to_str() {
        Some("on") | Some("true") => Ok(true),
        Some("off") | Some("false") => Ok(false),
        _ => Err(ConfigError::Invalid {
            option,
            value: value.to_string_lossy().into_owned(),
            expected: "on or off",
        }),
    }
}

/// Validate a frame upstream: a WebSocket URL with a host and no userinfo.
///
/// The relay dials this one URL for the process's lifetime, so a typo must be a startup error rather
/// than a feed that silently never connects. `ws`/`wss` only: the frame hop is a WebSocket, and an
/// `http` URL here would be a different kind of request than the handshake this code performs.
fn validate_frame_upstream(value: &str) -> Result<String, ()> {
    if !(value.starts_with("ws://") || value.starts_with("wss://")) {
        return Err(());
    }
    let authority = value
        .split_once("://")
        .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
        .unwrap_or_default();
    // A host is required, and userinfo is a credential in a URL that ends up in logs.
    if authority.is_empty() || authority.contains('@') {
        return Err(());
    }
    value
        .parse::<axum::http::Uri>()
        .map(|_| value.to_owned())
        .map_err(|_| ())
}

/// Validate a device id: 64 lowercase hex characters, the identity public key's spelling.
///
/// A typo must be a startup error rather than a feed that silently 403s: the device compares the
/// id byte for byte.
fn validate_device_id(value: &str) -> Result<(), ()> {
    let lowercase_hex = value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'));
    if value.len() == 64 && lowercase_hex && crate::hex::decode_32(value).is_some() {
        Ok(())
    } else {
        Err(())
    }
}

/// The panel door's device argument, in either spelling: a bare 64-hex id or `panel://<id>`.
///
/// The scheme belongs to the door (ADR D7): `mcp://` addresses the service namespace and is
/// refused here before any lookup. A URI's authority is the one `ServiceName` production, but the
/// panel requires a device id (P6), so a service name in that position is not a fallback. A bare
/// value keeps today's rule byte for byte.
pub fn panel_device(value: &str) -> Result<&str, PanelDeviceError> {
    if !value.contains("://") {
        return validate_device_id(value)
            .map(|()| value)
            .map_err(|()| PanelDeviceError::NotADeviceId);
    }
    let uri = ServiceUri::parse(value).map_err(|_| PanelDeviceError::Malformed)?;
    if uri.scheme() != UriScheme::Panel {
        return Err(PanelDeviceError::WrongDoor);
    }
    // The grammar has rejected every extra character, so the authority is exactly the tail of
    // the caller's value: returning a slice of the input keeps the answer borrowed from `value`.
    let id = value
        .split_once("://")
        .map(|(_, authority)| authority)
        .ok_or(PanelDeviceError::Malformed)?;
    validate_device_id(id)
        .map(|()| id)
        .map_err(|()| PanelDeviceError::NotADeviceId)
}

/// Why a panel-door device argument was refused. Every answer is bounded: no device, workspace
/// or service name is echoed back to the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelDeviceError {
    /// A bare or `panel://` value that is not a device id.
    NotADeviceId,
    /// `mcp://` (or another service scheme) at the panel door.
    WrongDoor,
    /// The marker was present but the URI itself was not well formed.
    Malformed,
}

impl PanelDeviceError {
    pub fn code(self) -> &'static str {
        match self {
            Self::WrongDoor => "wrong_door",
            _ => "invalid_service_uri",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Self::WrongDoor => "mcp:// addresses an MCP service; pass panel:// or a device id",
            Self::NotADeviceId => {
                "a panel address names one device id: 64 lowercase hex characters"
            }
            Self::Malformed => "that is not a v1 service address; pass panel://<device id>",
        }
    }

    fn expected(self) -> &'static str {
        self.detail()
    }
}

/// Why the service could not start.
///
/// The operator token and grant key are fatal: there is no development mode in which the console
/// invents one, because a service that starts with an unusable credential is the failure this
/// service exists to prevent.
#[derive(Debug)]
pub enum StartupError {
    /// The Access certificates named by `--access-jwks` could not be used.
    Access(String),
    /// A secret file could not be read.
    Unreadable {
        /// The flag that named the file.
        flag: &'static str,
        /// The path as given.
        path: PathBuf,
        /// The OS error.
        source: io::Error,
    },
    /// A secret file did not hold a 32-byte hex secret.
    BadSecret {
        /// The flag that named the file.
        flag: &'static str,
        /// The path as given.
        path: PathBuf,
        /// What the file must contain.
        expected: &'static str,
    },
    /// A secret file is readable by someone other than its owner.
    InsecurePermissions {
        /// What named the file: the flag, or the data file's role.
        name: &'static str,
        /// The path as given.
        path: PathBuf,
        /// The mode found, with the file-type bits masked off.
        mode: u32,
    },
    /// The data directory could not be created.
    DataDirectory {
        /// The directory as given.
        path: PathBuf,
        /// The OS error.
        source: io::Error,
    },
    /// The registry on disk exists but is not one this service wrote.
    Registry {
        /// The registry file.
        path: PathBuf,
        /// What is wrong with it.
        reason: String,
    },
    /// The enrollment-code file on disk exists but is not one this service wrote.
    EnrollmentCodes {
        /// The codes file.
        path: PathBuf,
        /// What is wrong with it.
        reason: String,
    },
    /// An environment variable held a value outside its closed domain.
    ///
    /// The startup reads of `SUMMRISE_CONSOLE_ALLOWED_ORIGINS` and
    /// `SUMMRISE_CONSOLE_SECURE_COOKIE` fail through this variant rather than
    /// silently falling back: an operator who typed a value meant it, and a
    /// mis-typed origin list or Secure mode must not quietly become a
    /// different security posture.
    EnvValue {
        /// The environment variable's name.
        name: &'static str,
        /// The value as given.
        value: String,
    },
}

impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartupError::Access(detail) => write!(f, "{ACCESS_JWKS_FLAG}: {detail}"),
            StartupError::Unreadable { flag, path, source } => {
                write!(f, "{flag}: cannot read {}: {source}", path.display())
            }
            StartupError::BadSecret {
                flag,
                path,
                expected,
            } => write!(f, "{flag}: {} must contain {expected}", path.display()),
            StartupError::InsecurePermissions { name, path, mode } => write!(
                f,
                "{name}: {} must be mode 0600, found {mode:04o}",
                path.display()
            ),
            StartupError::DataDirectory { path, source } => {
                write!(f, "{DATA_FLAG}: cannot create {}: {source}", path.display())
            }
            StartupError::Registry { path, reason } => {
                write!(f, "device registry {}: {reason}", path.display())
            }
            StartupError::EnrollmentCodes { path, reason } => {
                write!(f, "enrollment codes {}: {reason}", path.display())
            }
            StartupError::EnvValue { name, value } => write!(f, "{name}: {value}"),
        }
    }
}

impl std::error::Error for StartupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StartupError::Unreadable { source, .. } => Some(source),
            StartupError::DataDirectory { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Read the operator token: 32 bytes of hex, with the trailing newline an editor or installer
/// leaves behind. The file must be private: whoever can read it can mint sessions and grants.
pub(crate) fn load_operator_token(path: &Path) -> Result<[u8; 32], StartupError> {
    check_private_file(OPERATOR_TOKEN_FLAG, path)?;
    parse_secret(OPERATOR_TOKEN_FLAG, path)
}

/// Read the grant key's seed. The file must be private: a grant key another account can read is a
/// key that can mint grants for that account.
pub(crate) fn load_grant_key(path: &Path) -> Result<SigningKey, StartupError> {
    check_private_file(GRANT_KEY_FLAG, path)?;
    let seed = parse_secret(GRANT_KEY_FLAG, path)?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Read and verify the configured epoch subkey; `None` stays the root path, unchanged.
///
/// The chain is checked once here, against the same root the requests verify against and the
/// workspace epoch the mint will name: a subkey that cannot sign this workspace's assertions
/// refuses startup instead of failing every request later. Every refusal is a named error and
/// never a fallback to the root.
pub(crate) fn load_subkey(
    subkey: Option<&SubkeyConfig>,
    root: &ed25519_dalek::VerifyingKey,
    signed_epoch: u64,
    now_ms: u64,
) -> Result<Option<crate::assertion::Subkey>, StartupError> {
    let Some(subkey) = subkey else {
        return Ok(None);
    };
    check_private_file(SUBKEY_KEY_FLAG, &subkey.key_file)?;
    let seed = parse_secret(SUBKEY_KEY_FLAG, &subkey.key_file)?;
    let key = SigningKey::from_bytes(&seed);
    let bytes = fs::read(&subkey.certificate_file).map_err(|source| StartupError::Unreadable {
        flag: SUBKEY_CERTIFICATE_FLAG,
        path: subkey.certificate_file.clone(),
        source,
    })?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| StartupError::BadSecret {
            flag: SUBKEY_CERTIFICATE_FLAG,
            path: subkey.certificate_file.clone(),
            expected: "the root-signed subkey certificate as JSON",
        })?;
    let certificate = summrise_protocol::SubkeyCertificate::from_value(&value).map_err(|_| {
        StartupError::BadSecret {
            flag: SUBKEY_CERTIFICATE_FLAG,
            path: subkey.certificate_file.clone(),
            expected: "a certificate with an epoch, a 64-hex public key, issued_at_ms and a \
                       128-hex root signature",
        }
    })?;
    let chained = certificate
        .verify_chain(root, subkey.min_epoch, signed_epoch, now_ms)
        .map_err(|_| StartupError::BadSecret {
            flag: SUBKEY_CERTIFICATE_FLAG,
            path: subkey.certificate_file.clone(),
            expected: "a certificate that chains to this workspace root, is at or above the \
                       epoch floor, names the workspace epoch and is not expired",
        })?;
    if chained != key.verifying_key() {
        return Err(StartupError::BadSecret {
            flag: SUBKEY_KEY_FLAG,
            path: subkey.key_file.clone(),
            expected: "the key the certificate names",
        });
    }
    Ok(Some(crate::assertion::Subkey {
        key,
        certificate,
        min_epoch: subkey.min_epoch,
    }))
}

/// Read the device capability token sent on the frame upstream's handshake.
///
/// The file must be private like the other secrets: whoever can read it can watch the device's
/// screen, so a group- or world-readable copy is refused rather than quietly used.
pub(crate) fn load_ops_device_token(path: &Path) -> Result<String, StartupError> {
    check_private_file(OPS_DEVICE_TOKEN_FLAG, path)?;
    let bytes = fs::read(path).map_err(|source| StartupError::Unreadable {
        flag: OPS_DEVICE_TOKEN_FLAG,
        path: path.to_path_buf(),
        source,
    })?;
    let text = std::str::from_utf8(&bytes).map_err(|_| StartupError::BadSecret {
        flag: OPS_DEVICE_TOKEN_FLAG,
        path: path.to_path_buf(),
        expected: "a text token the WebSocket handshake can carry",
    })?;
    let token = text.trim();
    if token.is_empty() || axum::http::HeaderValue::from_str(token).is_err() {
        return Err(StartupError::BadSecret {
            flag: OPS_DEVICE_TOKEN_FLAG,
            path: path.to_path_buf(),
            expected: "a non-empty token the WebSocket handshake can carry",
        });
    }
    Ok(token.to_owned())
}

fn parse_secret(flag: &'static str, path: &Path) -> Result<[u8; 32], StartupError> {
    let bytes = fs::read(path).map_err(|source| StartupError::Unreadable {
        flag,
        path: path.to_path_buf(),
        source,
    })?;
    let text = std::str::from_utf8(&bytes).map_err(|_| StartupError::BadSecret {
        flag,
        path: path.to_path_buf(),
        expected: "64 hex characters (a 32-byte secret)",
    })?;

    hex::decode_32(text.trim()).ok_or_else(|| StartupError::BadSecret {
        flag,
        path: path.to_path_buf(),
        expected: "64 hex characters (a 32-byte secret)",
    })
}

/// Refuse a private file whose mode is not exactly 0600.
///
/// A missing file is not this check's business: every caller reads it next and reports that failure
/// with the name it was given by. The data files pass their role ("device registry") rather than a
/// flag, which is why the message names both the role and the path.
#[cfg(unix)]
pub(crate) fn check_private_file(name: &'static str, path: &Path) -> Result<(), StartupError> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(StartupError::Unreadable {
                flag: name,
                path: path.to_path_buf(),
                source,
            })
        }
    };
    let mode = metadata.permissions().mode() & 0o777;
    if mode != 0o600 {
        return Err(StartupError::InsecurePermissions {
            name,
            path: path.to_path_buf(),
            mode,
        });
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn check_private_file(_name: &'static str, _path: &Path) -> Result<(), StartupError> {
    // Windows has no POSIX mode to inspect. The ACL on the file and its directory is the install's
    // job; the process still refuses a file it cannot read, and never prints it.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_mesh_broker_is_optional_and_validated_at_startup() {
        let base = [
            OPERATOR_TOKEN_FLAG,
            "op.token",
            GRANT_KEY_FLAG,
            "grant.key",
            DATA_FLAG,
            "data",
        ];
        let mut with_mesh = base.to_vec();
        with_mesh.extend([MESH_BROKER_FLAG, "http://127.0.0.1:8080/"]);
        let config = Config::parse(args(&with_mesh)).expect("an http origin is accepted");
        assert_eq!(
            config.mesh_broker.as_deref(),
            Some("http://127.0.0.1:8080"),
            "the URL is validated and canonicalised once, at startup"
        );
        assert!(
            config.mesh_broker_trust.pins().is_empty(),
            "a plaintext loopback broker needs no pin"
        );

        let mut bad = base.to_vec();
        bad.extend([MESH_BROKER_FLAG, "https://broker.example"]);
        assert!(
            matches!(
                Config::parse(args(&bad)),
                Err(ConfigError::Invalid {
                    option: MESH_BROKER_FLAG,
                    ..
                })
            ),
            "an https broker without a pin must fail at startup"
        );

        let pin = summrise_mesh::Identity::generate().public_hex();
        let mut tls = base.to_vec();
        tls.extend([
            MESH_BROKER_FLAG,
            "https://broker.example:8443",
            MESH_BROKER_PIN_FLAG,
            pin.as_str(),
        ]);
        let config = Config::parse(args(&tls)).expect("https with a pin is accepted");
        assert_eq!(
            config.mesh_broker.as_deref(),
            Some("https://broker.example:8443"),
            "the canonical URL keeps the scheme the operator wrote"
        );
        assert_eq!(config.mesh_broker_trust.pins().len(), 1);

        let mut pin_with_http = base.to_vec();
        pin_with_http.extend([
            MESH_BROKER_FLAG,
            "http://127.0.0.1:8080",
            MESH_BROKER_PIN_FLAG,
            pin.as_str(),
        ]);
        assert!(
            matches!(
                Config::parse(args(&pin_with_http)),
                Err(ConfigError::Invalid {
                    option: MESH_BROKER_FLAG,
                    ..
                })
            ),
            "a pin with a plaintext broker could never be used"
        );

        let mut public_http = base.to_vec();
        public_http.extend([MESH_BROKER_FLAG, "http://203.0.113.9:8080"]);
        assert!(
            matches!(
                Config::parse(args(&public_http)),
                Err(ConfigError::Invalid {
                    option: MESH_BROKER_FLAG,
                    ..
                })
            ),
            "plaintext to a public address is refused by default"
        );

        let mut public_http_allowed = base.to_vec();
        public_http_allowed.extend([
            MESH_BROKER_FLAG,
            "http://203.0.113.9:8080",
            MESH_BROKER_ALLOW_INSECURE_FLAG,
        ]);
        let config =
            Config::parse(args(&public_http_allowed)).expect("the explicit opt-in allows it");
        assert_eq!(
            config.mesh_broker.as_deref(),
            Some("http://203.0.113.9:8080")
        );

        let mut public = base.to_vec();
        public.extend([MESH_BROKER_FLAG, "http://8.8.8.8:8080"]);
        assert!(
            matches!(
                Config::parse(args(&public)),
                Err(ConfigError::Invalid {
                    option: MESH_BROKER_FLAG,
                    ..
                })
            ),
            "a plaintext broker outside the local boundary must fail at startup"
        );

        let pin = "ab".repeat(32);
        let pinned = format!("https://127.0.0.1:8443#pin={pin}");
        let mut with_pin = base.to_vec();
        with_pin.extend([MESH_BROKER_FLAG, pinned.as_str()]);
        let config = Config::parse(args(&with_pin)).expect("a pinned https broker is accepted");
        assert_eq!(
            config.mesh_broker.as_deref(),
            Some("https://127.0.0.1:8443"),
            "the origin is what the readiness lookup speaks; the pin is C2-2's"
        );
    }

    #[test]
    fn ops_frame_upstream_and_credential_are_configured_together_and_validated() {
        let base = [
            OPERATOR_TOKEN_FLAG,
            "op.token",
            GRANT_KEY_FLAG,
            "grant.key",
            DATA_FLAG,
            "data",
        ];
        let device_id = "ab".repeat(32);
        let upstream = "ws://127.0.0.1:7738/ops/frames";

        // The preferred form: a device id, signed per attempt. The token file is the break-glass.
        let mut configured = base.to_vec();
        configured.extend([
            OPS_FRAME_UPSTREAM_FLAG,
            upstream,
            OPS_FRAME_DEVICE_FLAG,
            device_id.as_str(),
        ]);
        let config = Config::parse(args(&configured)).expect("a ws origin and a device id");
        assert_eq!(config.ops_frame_upstream.as_deref(), Some(upstream));
        assert_eq!(config.ops_frame_device.as_deref(), Some(device_id.as_str()));
        assert_eq!(config.ops_device_token_file, None);

        let mut token = base.to_vec();
        token.extend([
            OPS_FRAME_UPSTREAM_FLAG,
            upstream,
            OPS_DEVICE_TOKEN_FLAG,
            "device.token",
        ]);
        let config = Config::parse(args(&token)).expect("the legacy token file is still accepted");
        assert_eq!(
            config.ops_device_token_file,
            Some(PathBuf::from("device.token"))
        );
        assert_eq!(config.ops_frame_device, None);

        // Anything the relay cannot dial as a WebSocket is refused at startup.
        for bad in [
            "http://127.0.0.1:7738/ops/frames",
            "ws://",
            "ws:///ops/frames",
            "ws://user:pass@127.0.0.1:7738/ops/frames",
            "not a url",
        ] {
            let mut arguments = base.to_vec();
            arguments.extend([OPS_FRAME_UPSTREAM_FLAG, bad, OPS_DEVICE_TOKEN_FLAG, "t"]);
            assert!(
                matches!(
                    Config::parse(args(&arguments)),
                    Err(ConfigError::Invalid {
                        option: OPS_FRAME_UPSTREAM_FLAG,
                        ..
                    })
                ),
                "upstream={bad}"
            );
        }

        // A device id is 64 lowercase hex: a typo is a startup error, not a later 403.
        for bad in [
            "".to_owned(),
            "ab".repeat(31),
            "AB".repeat(32),
            "zz".repeat(32),
            format!("{}g", "ab".repeat(31)),
        ] {
            let mut arguments = base.to_vec();
            arguments.extend([
                OPS_FRAME_UPSTREAM_FLAG,
                upstream,
                OPS_FRAME_DEVICE_FLAG,
                bad.as_str(),
            ]);
            assert!(
                matches!(
                    Config::parse(args(&arguments)),
                    Err(ConfigError::Invalid {
                        option: OPS_FRAME_DEVICE_FLAG,
                        ..
                    })
                ),
                "device id={bad:?}"
            );
        }

        // Two credentials at once is ambiguous: one path is always chosen explicitly.
        let mut both = base.to_vec();
        both.extend([
            OPS_FRAME_UPSTREAM_FLAG,
            upstream,
            OPS_FRAME_DEVICE_FLAG,
            device_id.as_str(),
            OPS_DEVICE_TOKEN_FLAG,
            "device.token",
        ]);
        assert!(
            matches!(
                Config::parse(args(&both)),
                Err(ConfigError::Invalid {
                    option: OPS_FRAME_DEVICE_FLAG,
                    ..
                })
            ),
            "both credentials must be refused"
        );

        // Half a configuration is a named error, never a silent no-op.
        let mut upstream_only = base.to_vec();
        upstream_only.extend([OPS_FRAME_UPSTREAM_FLAG, upstream]);
        assert!(
            matches!(
                Config::parse(args(&upstream_only)),
                Err(ConfigError::Invalid {
                    option: OPS_FRAME_UPSTREAM_FLAG,
                    ..
                })
            ),
            "an upstream with no credential names the two alternatives"
        );
        let mut token_only = base.to_vec();
        token_only.extend([OPS_DEVICE_TOKEN_FLAG, "device.token"]);
        assert_eq!(
            Config::parse(args(&token_only)).expect_err("no upstream"),
            ConfigError::Missing(OPS_FRAME_UPSTREAM_FLAG)
        );
        let mut device_only = base.to_vec();
        device_only.extend([OPS_FRAME_DEVICE_FLAG, device_id.as_str()]);
        assert_eq!(
            Config::parse(args(&device_only)).expect_err("no upstream"),
            ConfigError::Missing(OPS_FRAME_UPSTREAM_FLAG)
        );
    }

    #[test]
    fn ops_device_token_file_is_private_and_non_empty() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "summrise-frame-token-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("device.token");

        std::fs::write(&path, "server-token\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            load_ops_device_token(&path).expect("a private token"),
            "server-token"
        );

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            load_ops_device_token(&path),
            Err(StartupError::InsecurePermissions {
                name: OPS_DEVICE_TOKEN_FLAG,
                ..
            })
        ));

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(&path, " \n").unwrap();
        assert!(matches!(
            load_ops_device_token(&path),
            Err(StartupError::BadSecret {
                flag: OPS_DEVICE_TOKEN_FLAG,
                ..
            })
        ));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_port_defaults_and_every_other_flag_is_required() {
        let config = Config::parse(args(&[
            OPERATOR_TOKEN_FLAG,
            "op.token",
            GRANT_KEY_FLAG,
            "grant.key",
            DATA_FLAG,
            "data",
        ]))
        .expect("the three required flags are enough");

        assert_eq!(config.operator_token_file, PathBuf::from("op.token"));
        assert_eq!(config.grant_key_file, PathBuf::from("grant.key"));
        assert_eq!(config.data, PathBuf::from("data"));
        assert_eq!(config.bind, DEFAULT_BIND);
        assert_eq!(config.port, DEFAULT_PORT);
    }

    #[test]
    fn the_ops_policy_defaults_to_view_and_refuses_takeover_until_named() {
        let base = [
            OPERATOR_TOKEN_FLAG,
            "op.token",
            GRANT_KEY_FLAG,
            "grant.key",
            DATA_FLAG,
            "data",
        ];
        let config = Config::parse(args(&base)).expect("the three required flags are enough");
        assert_eq!(config.ops_policy, OpsPolicy::default());
        assert!(
            config.ops_policy.view,
            "the operator's view is on by default"
        );
        assert!(!config.ops_policy.takeover, "takeover is never a default");

        let mut takeover = base.to_vec();
        takeover.extend([OPS_TAKEOVER_FLAG, "on"]);
        let config = Config::parse(args(&takeover)).expect("an explicit switch parses");
        assert!(config.ops_policy.takeover);

        let mut bad = base.to_vec();
        bad.extend([OPS_VIEW_FLAG, "maybe"]);
        assert!(matches!(
            Config::parse(args(&bad)),
            Err(ConfigError::Invalid {
                option: OPS_VIEW_FLAG,
                ..
            })
        ));
    }

    #[test]
    fn a_missing_flag_is_named() {
        let error = Config::parse(args(&[GRANT_KEY_FLAG, "grant.key", DATA_FLAG, "data"]))
            .expect_err("the operator token flag is required");

        assert_eq!(error, ConfigError::Missing(OPERATOR_TOKEN_FLAG));
        assert!(error.to_string().contains(OPERATOR_TOKEN_FLAG));
    }

    #[test]
    fn the_listener_defaults_to_loopback_and_binds_what_the_flag_names() {
        let config = Config::parse(args(&[
            OPERATOR_TOKEN_FLAG,
            "op.token",
            GRANT_KEY_FLAG,
            "grant.key",
            DATA_FLAG,
            "data",
        ]))
        .expect("the three required flags are enough");

        assert_eq!(config.bind, DEFAULT_BIND);
        assert_eq!(DEFAULT_BIND, IpAddr::V4(Ipv4Addr::LOCALHOST));

        let exposed = Config::parse(args(&[
            OPERATOR_TOKEN_FLAG,
            "op.token",
            GRANT_KEY_FLAG,
            "grant.key",
            DATA_FLAG,
            "data",
            BIND_FLAG,
            "0.0.0.0",
        ]))
        .expect("an explicit bind address is accepted");

        assert_eq!(exposed.bind, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    }

    #[test]
    fn a_bad_bind_address_is_an_error_not_a_default() {
        let error = Config::parse(args(&[
            OPERATOR_TOKEN_FLAG,
            "op.token",
            GRANT_KEY_FLAG,
            "grant.key",
            DATA_FLAG,
            "data",
            BIND_FLAG,
            "not-an-address",
        ]))
        .expect_err("a bind address must parse");

        assert!(matches!(error, ConfigError::Invalid { option, .. } if option == BIND_FLAG));
    }

    #[test]
    fn a_bad_port_is_an_error_not_a_default() {
        let error = Config::parse(args(&[
            OPERATOR_TOKEN_FLAG,
            "op.token",
            GRANT_KEY_FLAG,
            "grant.key",
            DATA_FLAG,
            "data",
            PORT_FLAG,
            "18080x",
        ]))
        .expect_err("a port must parse");

        assert!(matches!(error, ConfigError::Invalid { option, .. } if option == PORT_FLAG));
    }

    #[test]
    fn the_trusted_proxy_is_optional_and_must_name_one_address() {
        let base = [
            OPERATOR_TOKEN_FLAG,
            "op.token",
            GRANT_KEY_FLAG,
            "grant.key",
            DATA_FLAG,
            "data",
        ];

        let plain = Config::parse(args(&base)).expect("the three required flags are enough");
        assert_eq!(
            plain.trusted_proxy, None,
            "without the flag no header is believed"
        );

        let mut trusted = base.to_vec();
        trusted.extend([TRUSTED_PROXY_FLAG, "100.85.163.159"]);
        let config = Config::parse(args(&trusted)).expect("one proxy address is accepted");
        assert_eq!(
            config.trusted_proxy,
            Some(IpAddr::V4(Ipv4Addr::new(100, 85, 163, 159))),
            "the address is what the peer comparison will use"
        );

        for wildcard in ["0.0.0.0", "::"] {
            let mut bad = base.to_vec();
            bad.extend([TRUSTED_PROXY_FLAG, wildcard]);
            assert!(
                matches!(
                    Config::parse(args(&bad)),
                    Err(ConfigError::Invalid { option, .. }) if option == TRUSTED_PROXY_FLAG
                ),
                "a wildcard would mean believing every peer that can connect"
            );
        }

        let mut bad = base.to_vec();
        bad.extend([TRUSTED_PROXY_FLAG, "not-an-address"]);
        assert!(matches!(
            Config::parse(args(&bad)),
            Err(ConfigError::Invalid { option, .. }) if option == TRUSTED_PROXY_FLAG
        ));
    }

    /// N4: the panel door's argument is a device id, spelled bare or as `panel://<id>`.
    /// The authority is id-shaped only; a bare id keeps its old meaning byte for byte.
    #[test]
    fn a_panel_uri_names_the_frame_device_and_a_bare_id_is_unchanged() {
        let id = "ab".repeat(32);
        let panel = format!("panel://{id}");
        assert_eq!(panel_device(&panel), Ok(id.as_str()));
        assert_eq!(panel_device(&id), Ok(id.as_str()));
    }

    /// The wrong-door sentence is the ADR's bounded one, not a lookup or a guess.
    #[test]
    fn an_mcp_uri_at_the_panel_door_is_a_typed_wrong_door_refusal() {
        let error = panel_device("mcp://terminal").expect_err("the MCP scheme serves another door");
        assert_eq!(error.code(), "wrong_door");
        assert_eq!(
            error.detail(),
            "mcp:// addresses an MCP service; pass panel:// or a device id"
        );
    }

    /// Every malformed attempt is typed, bounded, and never repeats a device or workspace name.
    #[test]
    fn malformed_panel_addresses_are_typed_refusals() {
        let id = "ab".repeat(32);
        for value in [
            "panel://",
            "panel://terminal",
            format!("panel://{id}/view").as_str(),
            format!("panel://{}", "a".repeat(65)).as_str(),
            format!("panel://{}", "AB".repeat(32)).as_str(),
            "http://x",
        ] {
            let error = panel_device(value).expect_err("{value} is not a panel address");
            assert_eq!(error.code(), "invalid_service_uri", "{value}");
            let authority = value
                .split_once("://")
                .map(|(_, tail)| tail)
                .unwrap_or(value);
            if !authority.is_empty() {
                assert!(!error.detail().contains(authority), "no echo: {value}");
            }
        }
    }

    #[test]
    fn the_frame_device_flag_accepts_a_panel_uri_and_refuses_the_wrong_door() {
        let base = [
            OPERATOR_TOKEN_FLAG,
            "op.token",
            GRANT_KEY_FLAG,
            "grant.key",
            DATA_FLAG,
            "data",
            OPS_FRAME_UPSTREAM_FLAG,
            "ws://127.0.0.1:7738/ops/frames",
        ];
        let id = "ab".repeat(32);
        let panel = format!("panel://{id}");
        let mut uri = base.to_vec();
        uri.extend([OPS_FRAME_DEVICE_FLAG, panel.as_str()]);
        let config = Config::parse(args(&uri)).expect("the panel spelling configures the relay");
        assert_eq!(config.ops_frame_device.as_deref(), Some(panel.as_str()));

        let mut wrong = base.to_vec();
        wrong.extend([OPS_FRAME_DEVICE_FLAG, "mcp://terminal"]);
        assert!(matches!(
            Config::parse(args(&wrong)),
            Err(ConfigError::Invalid { option, .. }) if option == OPS_FRAME_DEVICE_FLAG
        ));
    }

    #[test]
    fn the_subkey_flags_are_one_deployment_fact() {
        let base = [
            OPERATOR_TOKEN_FLAG,
            "op.token",
            GRANT_KEY_FLAG,
            "grant.key",
            DATA_FLAG,
            "data",
        ];
        assert_eq!(
            Config::parse(args(&base)).expect("the root path").subkey,
            None
        );

        let mut both = base.to_vec();
        both.extend([
            SUBKEY_KEY_FLAG,
            "sub.key",
            SUBKEY_CERTIFICATE_FLAG,
            "sub.json",
        ]);
        let config = Config::parse(args(&both)).expect("a subkey");
        assert_eq!(
            config.subkey,
            Some(SubkeyConfig {
                key_file: PathBuf::from("sub.key"),
                certificate_file: PathBuf::from("sub.json"),
                min_epoch: 0,
            })
        );

        let mut with_floor = both.clone();
        with_floor.extend([SUBKEY_MIN_EPOCH_FLAG, "7"]);
        assert_eq!(
            Config::parse(args(&with_floor))
                .expect("a floor")
                .subkey
                .expect("the subkey")
                .min_epoch,
            7
        );

        let mut key_only = base.to_vec();
        key_only.extend([SUBKEY_KEY_FLAG, "sub.key"]);
        assert_eq!(
            Config::parse(args(&key_only)).expect_err("no certificate"),
            ConfigError::Missing(SUBKEY_CERTIFICATE_FLAG)
        );

        let mut cert_only = base.to_vec();
        cert_only.extend([SUBKEY_CERTIFICATE_FLAG, "sub.json"]);
        assert_eq!(
            Config::parse(args(&cert_only)).expect_err("no key"),
            ConfigError::Missing(SUBKEY_KEY_FLAG)
        );

        let mut floor_only = base.to_vec();
        floor_only.extend([SUBKEY_MIN_EPOCH_FLAG, "7"]);
        assert!(matches!(
            Config::parse(args(&floor_only)),
            Err(ConfigError::Invalid {
                option: SUBKEY_MIN_EPOCH_FLAG,
                ..
            })
        ));

        let mut bad_floor = both.clone();
        bad_floor.extend([SUBKEY_MIN_EPOCH_FLAG, "seven"]);
        assert!(matches!(
            Config::parse(args(&bad_floor)),
            Err(ConfigError::Invalid {
                option: SUBKEY_MIN_EPOCH_FLAG,
                ..
            })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn the_subkey_is_read_verified_and_refused_when_broken() {
        use std::os::unix::fs::PermissionsExt;

        const NOW: u64 = 1_700_000_000_000;
        let dir = std::env::temp_dir().join(format!(
            "summrise-subkey-config-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let root = SigningKey::from_bytes(&[0x51; 32]);
        let subkey_key = SigningKey::from_bytes(&[0x52; 32]);
        let certificate =
            summrise_protocol::sign_subkey(&root, 1, &subkey_key.verifying_key(), NOW);
        let key_path = dir.join("sub.key");
        let cert_path = dir.join("sub.json");
        std::fs::write(&key_path, "52".repeat(32)).unwrap();
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(
            &cert_path,
            serde_json::to_vec(&certificate).expect("a certificate"),
        )
        .unwrap();
        let subkey = SubkeyConfig {
            key_file: key_path.clone(),
            certificate_file: cert_path.clone(),
            min_epoch: 0,
        };

        // No subkey is the root path: no chain to check, nothing loaded.
        assert!(load_subkey(None, &root.verifying_key(), 1, NOW)
            .expect("the root path")
            .is_none());
        // A good chain loads the key it names.
        let loaded = load_subkey(Some(&subkey), &root.verifying_key(), 1, NOW)
            .expect("the chain verifies")
            .expect("a subkey");
        assert_eq!(loaded.certificate, certificate);
        assert_eq!(loaded.key.verifying_key(), subkey_key.verifying_key());
        assert_eq!(loaded.min_epoch, 0);

        // The floor is the deployment's: an older epoch refuses startup.
        let mut raised = subkey.clone();
        raised.min_epoch = 2;
        assert!(matches!(
            load_subkey(Some(&raised), &root.verifying_key(), 1, NOW),
            Err(StartupError::BadSecret {
                flag: SUBKEY_CERTIFICATE_FLAG,
                ..
            })
        ));
        // A workspace epoch the certificate does not name refuses too.
        assert!(matches!(
            load_subkey(Some(&subkey), &root.verifying_key(), 2, NOW),
            Err(StartupError::BadSecret {
                flag: SUBKEY_CERTIFICATE_FLAG,
                ..
            })
        ));
        // An expired certificate refuses.
        assert!(matches!(
            load_subkey(
                Some(&subkey),
                &root.verifying_key(),
                1,
                NOW + summrise_protocol::MAX_SUBKEY_CERT_AGE_MS + 1
            ),
            Err(StartupError::BadSecret {
                flag: SUBKEY_CERTIFICATE_FLAG,
                ..
            })
        ));
        // Another root refuses: the certificate does not chain to it.
        let other_root = SigningKey::from_bytes(&[0x53; 32]);
        assert!(matches!(
            load_subkey(Some(&subkey), &other_root.verifying_key(), 1, NOW),
            Err(StartupError::BadSecret {
                flag: SUBKEY_CERTIFICATE_FLAG,
                ..
            })
        ));
        // A key that is not the certificate's refuses, naming the key file.
        std::fs::write(&key_path, "54".repeat(32)).unwrap();
        assert!(matches!(
            load_subkey(Some(&subkey), &root.verifying_key(), 1, NOW),
            Err(StartupError::BadSecret {
                flag: SUBKEY_KEY_FLAG,
                ..
            })
        ));
        std::fs::write(&key_path, "52".repeat(32)).unwrap();
        // A second reader of the signing seed is refused before it is used.
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            load_subkey(Some(&subkey), &root.verifying_key(), 1, NOW),
            Err(StartupError::InsecurePermissions {
                name: SUBKEY_KEY_FLAG,
                ..
            })
        ));
        std::fs::remove_dir_all(&dir).ok();
    }
}
