//! The console's configuration shapes and the error parsing them produces.

use std::fmt;
use std::net::IpAddr;
use std::path::PathBuf;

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
