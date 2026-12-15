//! `summrise-launch` — the one process that writes the app binary (design §4.1, §4.4).
//!
//! The launcher exists for one reason: the process that repairs a missing app binary cannot be the
//! app binary. It is the root of the repair path, so the pure half below is deliberately boring:
//!
//! 1. **verify or restore** at every start — the app must hash to the current baseline generation's
//!    sha256, or that generation is copied over it (`current`, then `previous`, then a human);
//! 2. **supervise** the app child — at most three *consecutive* restarts; a child that stays up for
//!    [`STABLE_AFTER_MS`] resets the budget;
//! 3. **swap** through one staged pair and a baseline transaction — `pending` is written and synced,
//!    the app is replaced from it, two build-bound health probes must pass, and only then do
//!    `current` and `previous` rotate (fix design F1/F2/F4);
//! 4. **version an install** (2026-11-05 design) — a release lives in
//!    `<install>/versions/<name>/`, `current.txt` names the one to run, and an update is one atomic
//!    pointer write after the candidate has proven it can serve. Nothing running is ever overwritten.
//!
//! Everything in this module is pure or ordinary `std` I/O, so it is exercised by `cargo test` on
//! Linux. The SCM, process termination and the supervisor loop live in the Windows binary.

#![forbid(unsafe_code)]

mod baseline;
mod migration;
mod paths;
mod pointer;
mod probe;
mod repair_task;
mod rollback;
mod self_check;
mod swap;
mod token;
mod update_validation;
mod version;

pub use baseline::{
    append_repair_log, append_repair_record, commit_pending, discard_pending, ensure_baseline,
    install_pending_over_app, resolve_baseline, resolve_baseline_signed,
    resolve_baseline_signed_with, restore_current_app, restore_from_previous_at_startup,
    restore_previous_into_current, stage_pending, verify_or_restore, verify_or_restore_at_startup,
    Baseline, BaselineChoice, BaselineInstall, Generation,
};
pub use migration::{migrate_layout, Migration, MigrationHost};
pub use paths::{
    app_exe, app_pid_file, baseline_dir, baseline_exe, baseline_sidecar, console_link,
    current_pointer, flat_exe, flat_sidecar, generation_dir, generation_exe, generation_sidecar,
    install_token, launcher_pid_file, previous_pointer, repair_log, staged_exe, staged_sidecar,
    swap_request, swap_result, version_dir, version_exe, version_sidecar, versions_dir, APP_EXE,
    BASELINE_DIR, BASELINE_SIDECAR, CONSOLE_FILE, CURRENT_DIR, CURRENT_POINTER, FLAT_SIDECAR,
    LAUNCHER_EXE, PENDING_DIR, PREVIOUS_DIR, PREVIOUS_POINTER, REPAIR_LOG, STAGING_DIR,
    VERSIONS_DIR, VERSION_SIDECAR,
};
pub use pointer::{
    read_current_pointer, read_previous_pointer, stage_current_pointer, stage_pointer_write,
    validate_version_name, write_current_pointer, write_pointer, write_previous_pointer,
    AppLocation, Pointer, PointerWrite, Version, MAX_POINTER_BYTES, MAX_VERSION_NAME,
    ROLLBACK_AFTER_FAILED_STARTS,
};
pub use probe::{
    copy_probe_data, is_running_app_file, probe_candidate, CandidateHost, RUNNING_APP_FILES,
};
pub use repair_task::{
    ensure as ensure_repair_task, Outcome as RepairTaskOutcome, ToolRun as RepairTaskToolRun,
};
pub use rollback::{roll_back_pointer, PointerRollback, StartWatch};
pub use self_check::{inspect, Check, Report};
pub use swap::{
    now_ms, parse_swap_request, read_swap_request, write_swap_result, ReasonKind, SwapOutcome,
    SwapRequest, SwapRequestState, SwapResult,
};
pub use token::{token_action, token_text, TokenAction};
pub use update_validation::{
    parse_health_response, probe_health, validate_install_version, validate_install_version_with,
    validate_staged_pair, validate_staged_update, wait_healthy, HealthDocument, HealthError,
    StagedPair, INSTALL_VERSION_PUBKEYS,
};
pub use version::{
    commit_version, inspect_version, install_version, install_version_and_restart, locate_app,
    prepare_version, InstalledVersion, VersionProbe,
};

pub(crate) use baseline::inspect_generation;
#[cfg(test)]
use baseline::install_generation_pair;
use baseline::verify_any_signature;
pub(crate) use migration::stage_migration_version;
use pointer::{note_legacy_install, remove_pointer};

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The placeholder that ships when no release key was configured at build time.
///
/// All-zero is not a key anybody signs with: [`parse_pubkey`] refuses it by name
/// ([`SigError::Placeholder`]), so a swap is refused and a phase-1 update is a full reinstall.
pub const PLACEHOLDER_PUBKEY_HEX: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

/// The launcher public key, embedded at build time.
///
/// This key owns the **first generation**: the `--seed-sidecar` the installer is given, and the
/// baseline pair it copies into `baseline/current`. The launcher is never replaced by an update, so
/// changing this key is the deliberate full-reinstall boundary described in the phase-1 design.
///
/// The seam is **compile-time** (`SUMMRISE_LAUNCHER_PUBKEY` in the build environment), never a
/// runtime override: a key that can be swapped by the environment of a running service would make
/// the signature check optional. Without the variable the placeholder ships, and every seed is
/// refused by name.
pub const LAUNCHER_PUBKEY_HEX: &str = match option_env!("SUMMRISE_LAUNCHER_PUBKEY") {
    Some(key) => key,
    None => PLACEHOLDER_PUBKEY_HEX,
};

/// The release public key, embedded at build time.
///
/// This key owns **updates**: the app writes `<install>/summrise-device.new.json` from a
/// release-key-signed manifest, and the launcher verifies that staged pair before it stops the
/// running app. It is a second compile-time seam (`SUMMRISE_RELEASE_PUBKEY`) because one key cannot
/// be both the install boundary and the rotating release key. Without it, updates fail closed with
/// the placeholder refusal while the seed baseline still works.
pub const RELEASE_PUBKEY_HEX: &str = match option_env!("SUMMRISE_RELEASE_PUBKEY") {
    Some(key) => key,
    None => PLACEHOLDER_PUBKEY_HEX,
};

/// Port the app serves on when neither `--port` nor `SUMMRISE_PORT` is set. `7737` since 2026-11-04
/// (the operator's fleet convention; `18080` before it).
pub const DEFAULT_PORT: u16 = 7_737;

/// Number of random bytes in the install token (design §9.5; review I9).
pub const TOKEN_BYTES: usize = 32;

/// Copies allowed when repairing the app from a baseline generation before a human is needed.
pub const RESTORE_ATTEMPTS: u8 = 3;

/// Restarts allowed after consecutive child failures before the supervisor gives up.
pub const MAX_RESTARTS: u8 = 3;

/// Backoff before each restart, in order. The budget indexes this table; past its end, give up.
pub const RESTART_BACKOFF_MS: [u64; MAX_RESTARTS as usize] = [1_000, 2_000, 4_000];

/// How long a child must stay alive for its exit to not count as a consecutive failure.
pub const STABLE_AFTER_MS: u64 = 60_000;

/// A swap request older than this is discarded with `outcome:"refused"` (fix design F1).
pub const SWAP_REQUEST_TIMEOUT_MS: u64 = 10 * 60 * 1_000;

/// How many matching health answers in a row prove a newly started build.
pub const HEALTH_CONSECUTIVE_PROBES: u8 = 2;

/// How long a candidate gets to answer `/api/health` twice on its scratch port.
pub const CANDIDATE_HEALTH_TIMEOUT: Duration = Duration::from_secs(30);

/// The `JOB_OBJECT_LIMIT_*` flags of the supervisor's child job (Win32's fixed values: 0x2000
/// `KILL_ON_JOB_CLOSE`, 0x1000 `SILENT_BREAKAWAY_OK`).
///
/// `KILL_ON_JOB_CLOSE` is the promise to the SCM: a supervisor that dies takes the app it was
/// supervising with it, so the next start finds no orphan holding the port.
///
/// `SILENT_BREAKAWAY_OK` narrows that promise to the app itself. Without it a process the app
/// starts — a `runs.exec` command, the installer on an upgrade driven through the device — is in
/// the job too, and stopping the service closes the job and kills the very installer that asked for
/// the stop, before it can start the service again (measured 2026-11-06 on DESKTOP-9VH92BJ: a
/// silent install run through the device's own shell left `SummriseLaunch` stopped). The app's
/// descendants already have their own lifetimes (the browser owns a kill-on-close job, and a
/// console session ends with its pseudoconsole); the supervisor's job never promised to be their
/// custodian.
pub const CHILD_JOB_LIMITS: u32 = 0x2000 | 0x1000;

/// What a start-up verification found (or did).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Restore {
    /// The app binary exists and hashes to the baseline's sha256.
    Ok,
    /// The app was missing, empty or corrupt, and the baseline generation was copied over it.
    Restored,
    /// The launcher cannot repair this by itself; a human is needed. The string says why.
    NeedsHuman(String),
}

/// What the supervisor should do after the app child has exited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Start the child; nothing has failed yet.
    Start,
    /// Wait this long, then start the child again.
    RetryAfterMs(u64),
    /// Three consecutive restarts have already been tried; stop and surface the failure.
    GiveUp,
}

/// The exit code the launcher reports for a child that has finished. A give-up must look like a
/// failure to the SCM, so zero and Windows' negative crash codes map to 1; a positive code is kept.
/// A planned restart (exit 0) is retried by the budget, not reported as a failure.
pub fn failure_code(code: Option<i32>) -> u32 {
    code.map_or(1, |code| code.max(1) as u32)
}

/// Whether two Windows image paths name the same file. The kernel may report the verbatim form
/// (`\\?\C:\...`); the install's path is the ordinary form, so both are compared stripped of that
/// prefix and case-insensitively. This is a path comparison, not a file-name one: a second install
/// with the same executable name must not be mistaken for this one.
pub fn same_image(actual: &Path, expected: &Path) -> bool {
    let trim = |path: &Path| -> String {
        let text = path.to_string_lossy().into_owned();
        text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
    };
    trim(actual).eq_ignore_ascii_case(&trim(expected))
}

/// The consecutive-restart budget.
///
/// The budget is deliberately not a lifetime counter: a device that restarted once a month must
/// not give up on the fourth restart. A child that was alive for [`STABLE_AFTER_MS`] resets it,
/// because that exit is the start of a new failure sequence, not the end of an old one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RestartBudget {
    attempts: u8,
}

impl RestartBudget {
    pub fn new() -> RestartBudget {
        RestartBudget::default()
    }

    /// Restarts already spent in the current consecutive-failure sequence.
    pub fn attempts(&self) -> u8 {
        self.attempts
    }

    /// Account for one child exit and return the next action.
    ///
    /// `alive_for` is how long that child lived. A stable child clears the sequence before the
    /// action is chosen; only an actual retry consumes budget, so the action after the third
    /// restart is [`Action::GiveUp`] and stays there until a start succeeds.
    pub fn on_child_exit(&mut self, alive_for: Duration) -> Action {
        if alive_for >= Duration::from_millis(STABLE_AFTER_MS) {
            self.attempts = 0;
        }
        let action = next_action(self.attempts, true);
        if matches!(action, Action::RetryAfterMs(_)) {
            self.attempts = self.attempts.saturating_add(1);
        }
        action
    }
}

/// The signed facts about one build.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sidecar {
    /// The release version, e.g. `2.0.3`.
    pub version: String,
    /// The release channel the signature was made for, e.g. `stable`.
    pub channel: String,
    /// Lower-hex SHA-256 of the binary.
    pub sha256: String,
    /// Lower-hex ed25519 signature over `"{version}\n{channel}\n{sha256}"`.
    pub signature: String,
}

/// Why a sidecar's signature or shape could not be accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SigError {
    /// The launcher was built with the placeholder key, so no release can be trusted.
    Placeholder,
    /// The embedded/test public key is not 32 bytes of hex.
    BadPubkey,
    /// The version is empty or contains a newline, which would make the signed message ambiguous.
    MalformedVersion(String),
    /// The channel is empty or contains a newline, which would make the signed message ambiguous.
    MalformedChannel(String),
    /// The digest is not 64 hex characters.
    MalformedSha(String),
    /// The signature is not 64 bytes of hex.
    MalformedSignature(String),
    /// The signature is well-formed but does not verify over `"{version}\n{channel}\n{sha256}"`.
    BadSignature,
}

impl fmt::Display for SigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SigError::Placeholder => write!(
                f,
                "the launcher was built with the phase-1 placeholder release key (set \
                 SUMMRISE_LAUNCHER_PUBKEY for the seed baseline and SUMMRISE_RELEASE_PUBKEY for \
                 updates at build time)"
            ),
            SigError::BadPubkey => write!(f, "public key is not 32 bytes of hex"),
            SigError::MalformedVersion(version) => {
                write!(f, "version is empty or contains a newline: {version:?}")
            }
            SigError::MalformedChannel(channel) => {
                write!(f, "channel is empty or contains a newline: {channel:?}")
            }
            SigError::MalformedSha(sha) => write!(f, "sha256 is not 64 hex characters: {sha:?}"),
            SigError::MalformedSignature(sig) => {
                write!(f, "signature is not 64 bytes of hex: {sig:?}")
            }
            SigError::BadSignature => write!(f, "signature does not verify"),
        }
    }
}

impl std::error::Error for SigError {}

/// The launcher's own arguments: where the install lives, where mutable data lives, and the port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The install root; the app binary and the baseline live here.
    pub install: PathBuf,
    /// The writable data root; pid files live here.
    pub data: PathBuf,
    /// The loopback port the app serves on.
    pub port: u16,
}

/// Parse `--install`, `--data` and `--port`, defaulting the port from `env_port` and then
/// [`DEFAULT_PORT`], and the data directory to `<install>/data`.
pub fn parse_config(
    args: &[String],
    default_install: &Path,
    env_port: Option<&str>,
) -> Result<Config, String> {
    let mut install = default_install.to_path_buf();
    let mut data: Option<PathBuf> = None;
    let mut flag_port: Option<u16> = None;

    let mut index = 0;
    while index < args.len() {
        let flag = args[index].as_str();
        let value = args
            .get(index + 1)
            .ok_or_else(|| format!("{flag} needs a value"))?;
        match flag {
            "--install" => install = PathBuf::from(value),
            "--data" => data = Some(PathBuf::from(value)),
            "--port" => flag_port = Some(parse_port(value)?),
            other => return Err(format!("unknown argument: {other}")),
        }
        index += 2;
    }

    let port = match flag_port {
        Some(port) => port,
        None => match env_port.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => {
                parse_port(value).map_err(|_| format!("invalid SUMMRISE_PORT: {value:?}"))?
            }
            None => DEFAULT_PORT,
        },
    };
    let data = data.unwrap_or_else(|| install.join("data"));
    Ok(Config {
        install,
        data,
        port,
    })
}

fn parse_port(value: &str) -> Result<u16, String> {
    let port: u16 = value
        .parse()
        .map_err(|_| format!("invalid port: {value:?}"))?;
    if port == 0 {
        return Err("port must be between 1 and 65535".to_string());
    }
    Ok(port)
}

/// The remote link `--install-service` and `run` persist at `<data>/console.json`.
///
/// The file keeps its name for compatibility, and it carries the facts a supervised install
/// cannot put on the service's argv: the console's (URL and registration file) and the mesh's
/// (rendezvous broker, relay floor, and STUN reflector). On a supervised install neither a flag
/// nor the `SUMMRISE_*` environment exists — the SCM starts a fixed argv and `--install-service`
/// cannot set the service's environment — so this file is the one path that arms the console or
/// the mesh without starting a second app (C3).
///
/// Every field is optional and an absent one is omitted from the JSON rather than written as
/// `null`: an install with no mesh must not leave a file that claims one, and the app's own
/// resolution applies the same rule in reverse.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsoleLink {
    /// The console's base URL, when this install has a console.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The file holding the registration response (`id`, `token`) the console returned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_file: Option<PathBuf>,
    /// The mesh rendezvous broker's origin, when this install joins the mesh.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_broker: Option<String>,
    /// The mesh relay floor's address, when one is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_relay: Option<String>,
    /// The mesh STUN reflector's address, when one is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_stun: Option<String>,
    /// The broker's pinned Ed25519 public key (64 hex), when one is configured.
    ///
    /// A pin makes an `https://` broker trustworthy without a CA. It is persisted here because
    /// the supervised service's fixed argv cannot carry it either.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_broker_pin: Option<String>,
    /// The broker's next pin, trusted during a rotation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_broker_pin_next: Option<String>,
    /// Whether plaintext HTTP to a non-local broker is explicitly allowed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_broker_allow_insecure: Option<bool>,
    /// A second files root (`shared`, e.g. `H:\\tmp`) for supervised installs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_shared_root: Option<PathBuf>,
}

/// Check a broker value is the origin shape the rendezvous client dials.
///
/// The launcher refuses the spellings the app would refuse at startup: a supervised install that
/// persists an unusable broker registers a service that can only fail, and that failure belongs in
/// the installer's output, not in the service log an operator reads later. Only the shape is
/// checked here (`http://` or `https://`, an authority, no path/query/fragment): the launcher does
/// not depend on `summrise-mesh` and must not grow a second address classifier. The app's startup
/// check is authoritative for the boundary and the scheme/pin policy.
fn validate_mesh_broker(broker: &str) -> Result<(), String> {
    let text = broker.trim();
    let Some(authority) = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
    else {
        return Err(format!(
            "--mesh-broker expects an http:// or https:// host:port origin, got {text:?}"
        ));
    };
    // The app accepts an origin written with its empty path as either "" or "/"; every other path
    // is a URL the rendezvous client refuses.
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    let origin = !authority.is_empty()
        && !authority.starts_with('/')
        && !authority.contains('/')
        && !authority.contains('?')
        && !authority.contains('#')
        && !authority.chars().any(char::is_whitespace);
    if !origin {
        return Err(format!(
            "--mesh-broker expects an http:// or https:// host:port origin, got {text:?}"
        ));
    }
    Ok(())
}

/// Check a pin is the shape the app parses: 64 hex characters.
///
/// That it names a valid Ed25519 point is the mesh crate's rule, applied by the app at startup;
/// the launcher checks the cheap shape so a typo is refused before it is persisted.
fn validate_mesh_pin(flag: &str, pin: &str) -> Result<(), String> {
    let text = pin.trim();
    let shape = text.len() == 64 && text.chars().all(|c| c.is_ascii_hexdigit());
    if !shape {
        return Err(format!(
            "{flag} expects 64 hex characters (the broker's pin), got {text:?}"
        ));
    }
    Ok(())
}

/// Check the pin facts are consistent with each other and with the broker's scheme.
///
/// The rule is the app's, restated on the facts the launcher can see: a pin needs a broker it can
/// authenticate, a `https://` broker needs a pin, and a plaintext broker refuses one because it
/// would never be used. The address boundary itself is the app's check.
fn validate_mesh_trust(
    broker: Option<&str>,
    pin: Option<&str>,
    pin_next: Option<&str>,
) -> Result<(), String> {
    if pin_next.is_some() && pin.is_none() {
        return Err(
            "--mesh-broker-pin-next needs --mesh-broker-pin as well: a rotation pin is trusted \
             in addition to the current one, never instead of it"
                .to_string(),
        );
    }
    if pin.is_some() && broker.is_none() {
        return Err(
            "--mesh-broker-pin needs --mesh-broker as well: a pin nothing dials is a half-fact"
                .to_string(),
        );
    }
    let Some(broker) = broker else {
        return Ok(());
    };
    let text = broker.trim();
    let tls = text.starts_with("https://");
    match (tls, pin) {
        (true, None) => Err(
            "--mesh-broker https:// needs --mesh-broker-pin: a TLS broker is authenticated by its \
             pinned key, not by a CA"
                .to_string(),
        ),
        (false, Some(_)) => Err(
            "--mesh-broker-pin with a plaintext http:// broker is refused: the pin would never \
             be used - use https or drop the pin"
                .to_string(),
        ),
        _ => Ok(()),
    }
}

/// Check a relay value is the socket address the app parses.
///
/// A relay is a floor a rendezvous leads to, never a hostname the device resolves at startup: the
/// app parses it as [`SocketAddr`], so the launcher refuses the same spellings before persisting
/// one the service could not use.
fn validate_mesh_relay(relay: &str) -> Result<(), String> {
    let text = relay.trim();
    if text.parse::<SocketAddr>().is_err() {
        return Err(format!("--mesh-relay expects host:port, got {text:?}"));
    }
    Ok(())
}

/// Check a STUN reflector value is the socket address the app parses.
///
/// A reflector is an address, not a hostname: the app parses it as [`SocketAddr`], so the
/// launcher refuses the same spellings before persisting one the service could not use.
fn validate_mesh_stun(stun: &str) -> Result<(), String> {
    let text = stun.trim();
    if text.parse::<SocketAddr>().is_err() {
        return Err(format!("--mesh-stun expects host:port, got {text:?}"));
    }
    Ok(())
}

/// Split `--console-url` / `--console-token-file` out of a launcher argv.
///
/// The two console flags are all-or-nothing: a URL without a token file would arm a channel with no
/// credential, and the app would refuse the pair anyway. The mesh flags are the same pair rule in
/// the other direction: a broker alone is a direct-only mesh, but a relay without a broker could
/// never be reached. The rest of the arguments are returned untouched for [`parse_config`], so the
/// launcher keeps one spelling of install/data/port.
pub fn split_console_args(args: &[String]) -> Result<(Vec<String>, Option<ConsoleLink>), String> {
    let mut rest = Vec::with_capacity(args.len());
    let mut url: Option<String> = None;
    let mut token_file: Option<PathBuf> = None;
    let mut mesh_broker: Option<String> = None;
    let mut mesh_relay: Option<String> = None;
    let mut mesh_stun: Option<String> = None;
    let mut mesh_broker_pin: Option<String> = None;
    let mut mesh_broker_pin_next: Option<String> = None;
    let mut mesh_broker_allow_insecure: Option<bool> = None;
    let mut files_shared_root: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--console-url" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--console-url needs a value".to_string())?;
                url = Some(value.clone());
                index += 2;
            }
            "--console-token-file" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--console-token-file needs a value".to_string())?;
                token_file = Some(PathBuf::from(value));
                index += 2;
            }
            "--mesh-broker" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--mesh-broker needs a value".to_string())?;
                mesh_broker = Some(value.clone());
                index += 2;
            }
            "--mesh-relay" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--mesh-relay needs a value".to_string())?;
                mesh_relay = Some(value.clone());
                index += 2;
            }
            "--mesh-stun" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--mesh-stun needs a value".to_string())?;
                mesh_stun = Some(value.clone());
                index += 2;
            }
            "--mesh-broker-pin" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--mesh-broker-pin needs a value".to_string())?;
                mesh_broker_pin = Some(value.clone());
                index += 2;
            }
            "--mesh-broker-pin-next" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--mesh-broker-pin-next needs a value".to_string())?;
                mesh_broker_pin_next = Some(value.clone());
                index += 2;
            }
            "--mesh-broker-allow-insecure" => {
                mesh_broker_allow_insecure = Some(true);
                index += 1;
            }
            "--files-shared-root" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--files-shared-root needs a value".to_string())?;
                if value.trim().is_empty() {
                    return Err("--files-shared-root is empty".to_string());
                }
                files_shared_root = Some(PathBuf::from(value));
                index += 2;
            }
            _ => {
                rest.push(args[index].clone());
                index += 1;
            }
        }
    }

    // The console pair is all-or-nothing: a URL without a token file would arm a channel with no
    // credential, and the app refuses that pair too.
    match (&url, &token_file) {
        (Some(url), Some(token_file)) => {
            if url.trim().is_empty() {
                return Err("--console-url is empty".to_string());
            }
            if token_file.as_os_str().is_empty() {
                return Err("--console-token-file is empty".to_string());
            }
        }
        (Some(_), None) => {
            return Err(
                "--console-url needs --console-token-file as well: the console link is \
                 all-or-nothing"
                    .to_string(),
            )
        }
        (None, Some(_)) => {
            return Err(
                "--console-token-file needs --console-url as well: the console link is \
                 all-or-nothing"
                    .to_string(),
            )
        }
        (None, None) => {}
    }
    // The relay is the floor a rendezvous fallback lands on, and a STUN reflector only names the
    // address the rendezvous publishes. Without a broker neither could ever be used: refused here
    // for the same reason the app refuses it.
    if (mesh_relay.is_some() || mesh_stun.is_some()) && mesh_broker.is_none() {
        return Err(
            "--mesh-relay and --mesh-stun need --mesh-broker as well: a relay is the floor a \
             rendezvous leads to, and a reflector names an address the rendezvous publishes"
                .to_string(),
        );
    }
    if let Some(broker) = &mesh_broker {
        validate_mesh_broker(broker)?;
    }
    if let Some(pin) = &mesh_broker_pin {
        validate_mesh_pin("--mesh-broker-pin", pin)?;
    }
    if let Some(pin) = &mesh_broker_pin_next {
        validate_mesh_pin("--mesh-broker-pin-next", pin)?;
    }
    validate_mesh_trust(
        mesh_broker.as_deref(),
        mesh_broker_pin.as_deref(),
        mesh_broker_pin_next.as_deref(),
    )?;
    if let Some(relay) = &mesh_relay {
        validate_mesh_relay(relay)?;
    }
    if let Some(stun) = &mesh_stun {
        validate_mesh_stun(stun)?;
    }

    if url.is_none()
        && token_file.is_none()
        && mesh_broker.is_none()
        && mesh_relay.is_none()
        && mesh_stun.is_none()
        && mesh_broker_pin.is_none()
        && mesh_broker_pin_next.is_none()
        && mesh_broker_allow_insecure.is_none()
        && files_shared_root.is_none()
    {
        // Nothing to persist: an install with no remote facts leaves any previous link alone (the
        // operator's only disarm is to remove the file).
        return Ok((rest, None));
    }
    Ok((
        rest,
        Some(ConsoleLink {
            url,
            token_file,
            mesh_broker,
            mesh_relay,
            mesh_stun,
            mesh_broker_pin,
            mesh_broker_pin_next,
            mesh_broker_allow_insecure,
            files_shared_root,
        }),
    ))
}

/// Write the console link at `<data>/console.json`, owner-only on Unix.
///
/// It is a credential path (and on a shared box any reader could repoint the device's channel), so
/// the mode is 0600 at creation *and* after the rename, which is the same fail-closed shape the
/// installer uses for the token. The write is a random temporary sibling + rename: a crash can only
/// leave the previous link or a complete new one.
pub fn write_console_link(data: &Path, link: &ConsoleLink) -> Result<(), String> {
    fs::create_dir_all(data)
        .map_err(|error| format!("cannot create {}: {error}", data.display()))?;
    let path = console_link(data);
    let bytes = serde_json::to_vec(link)
        .map_err(|error| format!("cannot serialize the console link: {error}"))?;
    let (temporary, mut file) = create_temp_sibling(&path).map_err(|error| {
        format!(
            "cannot create the console link under {}: {error}",
            data.display()
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) = fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600)) {
            let _ = fs::remove_file(&temporary);
            return Err(format!(
                "cannot set the console link's mode to 0600 ({}): {error}",
                temporary.display()
            ));
        }
    }
    if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(format!("cannot write {}: {error}", temporary.display()));
    }
    drop(file);
    if let Err(error) = fs::rename(&temporary, &path) {
        let _ = fs::remove_file(&temporary);
        return Err(format!("cannot install {}: {error}", path.display()));
    }
    Ok(())
}

/// The link a launcher run writes: the operator's facts, with the token path made absolute and the
/// existing STUN reflector and broker pins kept when the rewrite names the mesh but not them.
///
/// A rewrite is a replacement, not a merge: the flags the operator passed are the link. The
/// reflector and the pins are the exceptions because they are mesh facts a broker/relay rewrite has
/// no reason to drop — losing the reflector silently disables the direct path the previous install
/// configured, and losing a pin locks every client out of a TLS broker. A rewrite that names a new
/// value replaces it; one that names the mesh without it keeps the existing one, and removing the
/// file is still how the operator disarms everything.
pub fn link_to_persist(data: &Path, link: &ConsoleLink) -> Result<ConsoleLink, String> {
    let mut link = ConsoleLink {
        url: link.url.clone(),
        token_file: link.token_file.as_deref().map(absolute),
        mesh_broker: link.mesh_broker.clone(),
        mesh_relay: link.mesh_relay.clone(),
        mesh_stun: link.mesh_stun.clone(),
        mesh_broker_pin: link.mesh_broker_pin.clone(),
        mesh_broker_pin_next: link.mesh_broker_pin_next.clone(),
        mesh_broker_allow_insecure: link.mesh_broker_allow_insecure,
        files_shared_root: link.files_shared_root.as_deref().map(absolute),
    };
    if link.mesh_broker.is_some() {
        let persisted = read_persisted_mesh(data)?;
        if link.mesh_stun.is_none() {
            link.mesh_stun = persisted.mesh_stun;
        }
        if link.mesh_broker_pin.is_none() {
            link.mesh_broker_pin = persisted.mesh_broker_pin;
        }
        if link.mesh_broker_pin_next.is_none() {
            link.mesh_broker_pin_next = persisted.mesh_broker_pin_next;
        }
        if link.mesh_broker_allow_insecure.is_none() {
            link.mesh_broker_allow_insecure = persisted.mesh_broker_allow_insecure;
        }
    }
    Ok(link)
}

/// The mesh facts a previous launcher run persisted that a rewrite must not drop.
///
/// Read leniently: `--enroll` preserves fields this launcher does not know, and an unknown field
/// must not make a rewrite fail. Only the fields this launcher needs to carry forward are read.
#[derive(Default)]
struct PersistedMesh {
    mesh_stun: Option<String>,
    mesh_broker_pin: Option<String>,
    mesh_broker_pin_next: Option<String>,
    mesh_broker_allow_insecure: Option<bool>,
}

fn read_persisted_mesh(data: &Path) -> Result<PersistedMesh, String> {
    #[derive(Deserialize)]
    struct Persisted {
        #[serde(default)]
        mesh_stun: Option<String>,
        #[serde(default)]
        mesh_broker_pin: Option<String>,
        #[serde(default)]
        mesh_broker_pin_next: Option<String>,
        #[serde(default)]
        mesh_broker_allow_insecure: Option<bool>,
    }

    let path = console_link(data);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(PersistedMesh::default())
        }
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let persisted: Persisted = serde_json::from_slice(&bytes)
        .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
    Ok(PersistedMesh {
        mesh_stun: persisted.mesh_stun,
        mesh_broker_pin: persisted.mesh_broker_pin,
        mesh_broker_pin_next: persisted.mesh_broker_pin_next,
        mesh_broker_allow_insecure: persisted.mesh_broker_allow_insecure,
    })
}

/// The absolute spelling of a path, or the path itself when the OS refuses one.
fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The SCM service's argv for this install, as values rather than a hand-built vector.
///
/// One spelling shared by the installer (which registers it), the service (which parses it), and
/// the tests: the data directory on this argv is also where `<data>/console.json` lives, and the
/// two must name the same directory.
pub fn service_launch_arguments(install: &Path, data: &Path, port: u16) -> Vec<std::ffi::OsString> {
    vec![
        std::ffi::OsString::from("service"),
        std::ffi::OsString::from("--install"),
        install.as_os_str().to_os_string(),
        std::ffi::OsString::from("--data"),
        data.as_os_str().to_os_string(),
        std::ffi::OsString::from("--port"),
        std::ffi::OsString::from(port.to_string()),
    ]
}

/// The app child's argv: where it lives, where it writes, and the release identity it must report.
///
/// Wait until the loopback port can actually be **bound**.
///
/// A connect probe answers "is something accepting", which is not the question a restart asks: on
/// Windows a bind fails while the previous listener's connections are still in the kernel (Rust sets
/// `SO_REUSEADDR` only on Unix), and a connect probe cannot see that — the 2026-11-04 canary swap
/// killed the app, spawned its replacement into exactly that window, and the fleet went dark. This
/// binds, drops, and answers the one question that matters.
pub fn wait_for_bindable_port(port: u16, timeout: Duration) -> Result<(), String> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let deadline = Instant::now() + timeout;
    loop {
        match std::net::TcpListener::bind(address) {
            Ok(listener) => {
                drop(listener);
                return Ok(());
            }
            Err(error) => {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "port {port} is still not bindable after {}s: {error}",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// The three release facts come from the sidecar the launcher actually booted (F6 plus the channel
/// fix): `install.version`, the baseline digest and `install.channel` in `state.json`, and
/// `/api/health`, are all readings of this one argv. A canary sidecar therefore cannot record a
/// stable install, and a restart under a stable sidecar flips the record back.
pub fn app_arguments(config: &Config, sidecar: &Sidecar) -> Vec<std::ffi::OsString> {
    vec![
        std::ffi::OsString::from("--install"),
        config.install.as_os_str().to_os_string(),
        std::ffi::OsString::from("--data"),
        config.data.as_os_str().to_os_string(),
        std::ffi::OsString::from("--port"),
        std::ffi::OsString::from(config.port.to_string()),
        std::ffi::OsString::from("--release-version"),
        std::ffi::OsString::from(&sidecar.version),
        std::ffi::OsString::from("--release-sha"),
        std::ffi::OsString::from(&sidecar.sha256),
        std::ffi::OsString::from("--release-channel"),
        std::ffi::OsString::from(&sidecar.channel),
        // The token path travels with the install, not with this binary: a non-default `--data`
        // must keep naming the same secret the installer minted.
        std::ffi::OsString::from("--token-file"),
        install_token(&config.data).as_os_str().to_os_string(),
    ]
}

/// Split the arguments that follow `service` into the SCM service name and the launcher's own flags.
///
/// The name is an argument rather than a constant because the SCM's dispatcher table is keyed by it:
/// a process whose `StartServiceCtrlDispatcher` table says `SummriseLaunch` cannot be started as a
/// service registered under any other name — the dispatcher refuses with `ERROR_SERVICE_NOT_IN_EXE`
/// and the start fails with no useful log. The Windows lifecycle test registers `SummriseDeviceTest`
/// through `sc.exe` to prove that a registration we did not write still runs; that requires this
/// seam. The default stays the installer's name, so an ordinary service is unchanged.
///
/// Everything except `--service-name <NAME>` is passed through untouched for [`parse_config`] to
/// accept or refuse, keeping one spelling of the install/data/port flags.
pub fn parse_service_args(
    args: &[String],
    default_name: &str,
) -> Result<(String, Vec<String>), String> {
    let mut name = default_name.to_string();
    let mut flags = Vec::with_capacity(args.len());
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--service-name" {
            let value = args
                .get(index + 1)
                .ok_or_else(|| "--service-name needs a value".to_string())?;
            // A value that starts with `-` is the next flag, not a name; accepting it would silently
            // eat `--install` and leave the launcher with no install directory.
            if value.is_empty() || value.starts_with('-') {
                return Err(format!(
                    "--service-name needs a service name, got {value:?}"
                ));
            }
            name = value.clone();
            index += 2;
        } else {
            flags.push(args[index].clone());
            index += 1;
        }
    }
    Ok((name, flags))
}

/// Lower-hex SHA-256 of `bytes`.
pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_encode(&hasher.finalize())
}

/// Lower-hex SHA-256 of a file, streamed so the app binary is never held in memory.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

/// Lower-hex encoding, used for digests and signatures in sidecars.
pub fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a String cannot fail.
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    let (pairs, remainder) = text.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|pair| {
            let high = (pair[0] as char).to_digit(16)?;
            let low = (pair[1] as char).to_digit(16)?;
            Some((high * 16 + low) as u8)
        })
        .collect()
}

pub(crate) fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Decode the embedded release public key (or a test key) from its hex form.
///
/// The placeholder is refused by name rather than left to fail as a bad point: the caller must be
/// able to say "this build cannot trust releases" instead of "this key is malformed", because the
/// two have different fixes (rebuild with a key vs. repair a sidecar).
pub fn parse_pubkey(hex: &str) -> Result<VerifyingKey, SigError> {
    if hex.eq_ignore_ascii_case(PLACEHOLDER_PUBKEY_HEX) {
        return Err(SigError::Placeholder);
    }
    let bytes = hex_decode(hex).ok_or(SigError::BadPubkey)?;
    let bytes: [u8; 32] = bytes.try_into().map_err(|_| SigError::BadPubkey)?;
    VerifyingKey::from_bytes(&bytes).map_err(|_| SigError::BadPubkey)
}

/// Verify a sidecar's ed25519 signature over exactly `"{version}\n{channel}\n{sha256}"`.
///
/// The newlines are part of the signed message so a version or a channel cannot be moved into the
/// digest and produce a second valid reading of the same signature. The three fields are
/// shape-checked first, so `BadSignature` means a real signature over other bytes, not a typo in a
/// hex string or a smuggled separator. The channel is part of the release's signed identity: a
/// canary artifact cannot be replayed as stable.
pub fn verify_signature(sidecar: &Sidecar, pubkey: &VerifyingKey) -> Result<(), SigError> {
    if sidecar.version.is_empty()
        || sidecar.version.contains('\n')
        || sidecar.version.contains('\r')
    {
        return Err(SigError::MalformedVersion(sidecar.version.clone()));
    }
    if sidecar.channel.is_empty()
        || sidecar.channel.contains('\n')
        || sidecar.channel.contains('\r')
    {
        return Err(SigError::MalformedChannel(sidecar.channel.clone()));
    }
    if !is_sha256_hex(&sidecar.sha256) {
        return Err(SigError::MalformedSha(sidecar.sha256.clone()));
    }
    let signature = hex_decode(&sidecar.signature)
        .filter(|bytes| bytes.len() == 64)
        .ok_or_else(|| SigError::MalformedSignature(sidecar.signature.clone()))?;
    let signature = Signature::from_slice(&signature)
        .map_err(|_| SigError::MalformedSignature(sidecar.signature.clone()))?;
    let message = format!(
        "{}\n{}\n{}",
        sidecar.version, sidecar.channel, sidecar.sha256
    );
    pubkey
        .verify_strict(message.as_bytes(), &signature)
        .map_err(|_| SigError::BadSignature)
}

/// Read a sidecar JSON file.
/// The most a sidecar may be. A sidecar is a version, a digest, a channel and a signature — a few
/// hundred bytes; anything larger is not this file.
pub const MAX_SIDECAR_BYTES: u64 = 64 * 1024;

/// The most a swap request may be: two digests, a version and a timestamp.
pub const MAX_SWAP_REQUEST_BYTES: u64 = 16 * 1024;

/// What a bounded read found.
enum CappedRead {
    Bytes(Vec<u8>),
    /// The file is not there. A caller decides whether that is an absent request or a broken sidecar.
    Missing,
    Failed(String),
}

/// Read at most `limit` bytes of `path`, refusing a file that is larger.
///
/// The staged sidecar and the swap request live in the install directory, which the app can write.
/// A supervisor that reads whatever sits there into memory on every two-second poll trusts the app
/// to be small; a multi-gigabyte file (or a hardlink to one) would be the whole machine's memory.
fn read_capped(path: &Path, limit: u64) -> CappedRead {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return CappedRead::Missing,
        Err(error) => {
            return CappedRead::Failed(format!("cannot read {}: {error}", path.display()))
        }
    };
    let metadata = match file.metadata() {
        Ok(metadata) => metadata,
        Err(error) => {
            return CappedRead::Failed(format!("cannot stat {}: {error}", path.display()))
        }
    };
    if metadata.len() > limit {
        return CappedRead::Failed(format!(
            "{} is {} bytes; the limit is {limit}",
            path.display(),
            metadata.len()
        ));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    if let Err(error) = std::io::Read::take(file, limit).read_to_end(&mut bytes) {
        return CappedRead::Failed(format!("cannot read {}: {error}", path.display()));
    }
    CappedRead::Bytes(bytes)
}

pub fn load_sidecar(path: &Path) -> Result<Sidecar, String> {
    let bytes = match read_capped(path, MAX_SIDECAR_BYTES) {
        CappedRead::Bytes(bytes) => bytes,
        CappedRead::Missing => return Err(format!("cannot read {}: not found", path.display())),
        CappedRead::Failed(message) => return Err(message),
    };
    serde_json::from_slice(&bytes)
        .map_err(|error| format!("cannot parse sidecar {}: {error}", path.display()))
}

/// Create a brand-new temporary sibling of `path` with an unpredictable name.
///
/// `create_new` is the security property (NEW-8): the old fixed `.tmp` name could be pre-planted as
/// a symlink and `File::create` would follow it, writing the release bytes through the link. A
/// random suffix means the name cannot be guessed, and `create_new` refuses even an exact match, so
/// a planted file can only make the write retry under another name — never redirect it. The name
/// keeps the destination's name so a human reading a directory can tell what a leftover belongs to.
fn create_temp_sibling(path: &Path) -> io::Result<(PathBuf, File)> {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    let name = path
        .file_name()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} has no file name", path.display()),
            )
        })?
        .to_string_lossy()
        .into_owned();
    for _ in 0..16 {
        // `RandomState` is seeded from OS entropy per hasher, so the nonce is not derivable from the
        // clock or the pid; the retry loop covers the (astronomically unlikely) collision.
        let nonce = RandomState::new().build_hasher().finish();
        let temporary = path.with_file_name(format!(".{name}.{nonce:016x}.tmp"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "cannot create a temporary file beside {} after 16 attempts",
            path.display()
        ),
    ))
}

/// Flush a directory entry after a rename.
///
/// On Unix this is the fsync that makes a directory rename durable. Windows has no portable
/// directory fsync: a directory is opened with `FILE_FLAG_BACKUP_SEMANTICS` and `FlushFileBuffers`
/// is attempted; some filesystems refuse it by handle, and NTFS's journal still orders the rename,
/// so the two documented "not supported" errors are tolerated rather than turning every swap into a
/// rollback.
pub(crate) fn sync_dir(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const ERROR_ACCESS_DENIED: i32 = 5;
        const ERROR_INVALID_HANDLE: i32 = 6;
        let file = match fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED) => return Ok(()),
            Err(error) => return Err(error),
        };
        match file.sync_all() {
            Ok(()) => Ok(()),
            Err(error)
                if matches!(
                    error.raw_os_error(),
                    Some(ERROR_INVALID_HANDLE) | Some(ERROR_ACCESS_DENIED)
                ) =>
            {
                // Not every Windows filesystem/volume exposes a handle-flush for directories.
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
    #[cfg(not(windows))]
    {
        File::open(path)?.sync_all()
    }
}

/// Rename through a short retry window on Windows.
///
/// `TerminateProcess`/`Child::wait` signal that a process is gone, but Windows can keep its image
/// mapped for a moment (an antivirus filter is the usual owner of that delay). Replacing the app
/// binary immediately then fails with a sharing violation, which would turn a healthy update into a
/// rollback. Twenty 100 ms attempts cover the observed teardown without hiding a real permission
/// error; on Unix the predicate is false and the rename is attempted exactly once.
pub(crate) fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    retry_transient(
        || fs::rename(from, to),
        replace_may_be_transient,
        REPLACE_ATTEMPTS,
    )
}

/// The swap's copy, with the same teardown window as the rename: a killed child's image (or an
/// antivirus filter) can hold the destination — or the freshly written source — for longer than a
/// single attempt allows, and a ten-second budget is far below the swap's health deadline.
pub(crate) fn copy_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    retry_transient(
        || copy_file_synced(from, to),
        replace_may_be_transient,
        REPLACE_ATTEMPTS,
    )
}

/// Twenty attempts of one second, in hundred-millisecond steps: the observed teardown window.
const REPLACE_ATTEMPTS: u32 = 100;

/// Run `op`, retrying while `transient` says the error can pass and attempts remain.
fn retry_transient<T>(
    mut op: impl FnMut() -> io::Result<T>,
    mut transient: impl FnMut(&io::Error) -> bool,
    attempts: u32,
) -> io::Result<T> {
    let mut attempt = 0u32;
    loop {
        match op() {
            Ok(value) => return Ok(value),
            Err(error) if attempt < attempts && transient(&error) => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(windows)]
fn replace_may_be_transient(error: &io::Error) -> bool {
    // ERROR_ACCESS_DENIED / ERROR_SHARING_VIOLATION, both of which a closing image can produce.
    error.kind() == io::ErrorKind::PermissionDenied
        || matches!(error.raw_os_error(), Some(5) | Some(32))
}

#[cfg(not(windows))]
fn replace_may_be_transient(_error: &io::Error) -> bool {
    false
}

/// Write `bytes` to `path` atomically: random `.tmp`, `sync_all`, rename, then flush the directory.
fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let (tmp, mut file) = create_temp_sibling(path)?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    drop(file);
    if let Err(error) = rename_with_retry(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    if let Some(parent) = path.parent() {
        sync_dir(parent)?;
    }
    Ok(())
}

/// Copy `from` to `to` through a random `.tmp` sibling, syncing the bytes before the rename so a
/// crash cannot leave a half-written app binary behind.
pub(crate) fn copy_file_synced(from: &Path, to: &Path) -> io::Result<()> {
    if from == to {
        return Ok(());
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    let (tmp, mut target) = create_temp_sibling(to)?;
    let copied = (|| -> io::Result<()> {
        let mut source = File::open(from)?;
        io::copy(&mut source, &mut target)?;
        target.sync_all()
    })();
    drop(target);
    if let Err(error) = copied {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    if let Err(error) = rename_with_retry(&tmp, to) {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    if let Some(parent) = to.parent() {
        sync_dir(parent)?;
    }
    Ok(())
}

/// Write a sidecar JSON file atomically, with the same `.tmp` + `sync_all` + rename discipline as
/// the app's state file.
pub fn save_sidecar(path: &Path, sidecar: &Sidecar) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(sidecar).map_err(io::Error::other)?;
    write_atomic_bytes(path, &bytes)
}

/// The state document the serving app writes under `<data>`.
pub const STATE_FILE: &str = "state.json";

/// Read the rollback memory from `<data>/state.json`.
///
/// The launcher's operator-only `--apply` path is the last resort when no supervisor is serving, so
/// it must see the device's memory before it installs an artifact this device already rejected. A
/// document it cannot read is reported; the caller decides (review I3: the operator is not blocked,
/// but silence is not allowed either).
pub fn read_rolled_back(data: &Path) -> Result<Vec<summrise_core::RolledBackArtifact>, String> {
    let path = data.join(STATE_FILE);
    let bytes = fs::read(&path).map_err(|error| {
        format!(
            "cannot read the rollback memory {}: {error}",
            path.display()
        )
    })?;
    let document = String::from_utf8(bytes).map_err(|_| {
        format!(
            "the state document {} is not valid UTF-8, so its rollback memory cannot be read",
            path.display()
        )
    })?;
    let state = summrise_core::State::parse(&document).map_err(|error| {
        format!(
            "cannot read the rollback memory {}: {error}",
            path.display()
        )
    })?;
    Ok(state.rolled_back)
}

/// The remembered rollback of `sha256` at `<data>/state.json`, or `None` when it is not there.
pub fn remembered_rollback(
    data: &Path,
    sha256: &str,
) -> Result<Option<summrise_core::RolledBackArtifact>, String> {
    Ok(read_rolled_back(data)?
        .into_iter()
        .find(|artifact| artifact.sha256.eq_ignore_ascii_case(sha256)))
}

/// Append the operator's `--apply` exception to `<data>/events.jsonl`.
///
/// `--apply` does not block on a remembered digest — the operator is the last resort — so the audit
/// line is how the exception survives the command that made it.
pub fn append_operator_rollback_event(
    data: &Path,
    version: &str,
    sha256: &str,
    rolled_back_at_ms: u64,
) -> io::Result<()> {
    let line = serde_json::json!({
        "ts_ms": now_ms(),
        "event": "operator_apply_rolled_back",
        "version": version,
        "sha256": sha256,
        "rolled_back_at_ms": rolled_back_at_ms,
    });
    let mut text = line.to_string();
    text.push('\n');
    fs::create_dir_all(data)?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data.join("events.jsonl"))?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

pub(crate) fn app_defect(app: &Path, expected_sha256: &str) -> Option<String> {
    let metadata = match fs::metadata(app) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Some("missing".to_string())
        }
        Err(error) => return Some(format!("unreadable: {error}")),
    };
    if !metadata.is_file() {
        return Some("not a regular file".to_string());
    }
    if metadata.len() == 0 {
        return Some("zero-length".to_string());
    }
    match sha256_file(app) {
        Ok(hash) if hash.eq_ignore_ascii_case(expected_sha256) => None,
        Ok(hash) => Some(format!("sha256 {hash} does not match {expected_sha256}")),
        Err(error) => Some(format!("unreadable: {error}")),
    }
}

/// Decide whether to start, wait and retry, or give up.
///
/// `child_exited` is false only before any child has been attempted: that is the first start. Once a
/// child has exited (or a spawn failed), `attempts` counts the restarts already performed in the
/// current consecutive-failure sequence, so `attempts < 3` yields the next backoff and
/// `attempts >= 3` gives up — at most three restarts. [`RestartBudget`] owns the sequence and the
/// 60-second reset.
pub fn next_action(attempts: u8, child_exited: bool) -> Action {
    if !child_exited {
        return Action::Start;
    }
    RESTART_BACKOFF_MS
        .get(attempts as usize)
        .map(|backoff| Action::RetryAfterMs(*backoff))
        .unwrap_or(Action::GiveUp)
}

/// **THE PORT THE PRODUCT PRINTS IS THE PORT THE PRODUCT SHIPS (the eighty-fourth list).**
///
/// Measured 2026-11-10: `DEFAULT_PORT` is 7737 — with this crate's own note "*the operator's fleet
/// convention; `18080` before it*" — while `win.rs`'s usage text told a reader *"The port defaults to
/// SUMMRISE_PORT, then 18080"* and the device's panel printed `http://127.0.0.1:18080/mcp` as the endpoint a
/// client should paste. A reader who follows the usage text starts the service on a port the fleet no longer
/// expects; the panel's endpoint points at a port nothing listens on.
///
/// The fix is one constant read by the text, and this check: the number must not appear in the usage prose.
#[cfg(test)]
mod port_text_tests {
    #[test]
    fn the_usage_text_names_the_port_the_binary_uses() {
        let usage = include_str!("win/cli.rs");
        let Some(first) = usage.find("The port defaults to SUMMRISE_PORT, then") else {
            panic!("the usage text states the port's default");
        };
        let tail = &usage[first..];
        let end = tail.find('.').expect("the sentence ends");
        let sentence = &tail[..end];
        assert!(
            sentence.contains("{}"),
            "the sentence interpolates the constant rather than spelling a number: {sentence}"
        );
        assert!(
            !sentence.contains("18080") && !sentence.contains("7737"),
            "a number in the sentence is one the binary can drift from: {sentence}"
        );
        assert_eq!(
            super::DEFAULT_PORT,
            7_737,
            "the default the sentence now states"
        );
    }
}

#[cfg(test)]
mod tests;

/// Whether a Windows session can host the tray shell.
///
/// `WTSActive` (0) is the console session at the desktop, `WTSConnected` (1) is an RDP session with
/// its user attached, and `WTSDisconnected` (4) is an RDP session whose user is still signed in but
/// whose client is gone. The last is the one an upgrade used to miss: the installer's start-shell
/// task ran while nobody was connected, found no *active* session, and the icon only came back at
/// the next sign-in. A shell started in a disconnected session is waiting when the user reconnects.
pub fn session_can_start_shell(state: u32) -> bool {
    matches!(state, 0 | 1 | 4)
}

/// Which local surface `--start-shell` runs: the installed Electron desktop app first
/// (`desktop\SummriseDesktop.exe`), else the Rust shell fallback. P1 ships both — Electron is the
/// surface, and `summrise-shell.exe` remains the transitional fallback (removed in P2). One
/// surface per start: desktop wins whenever it is present, even if a stale Rust shell is beside it.
/// The creator of an Electron-surfaced start is only ever the launcher; the Electron host owns the
/// helper and its parent pin. For the Rust fallback, the helper start that follows anchors to the
/// shell process in the session (see the shell crate's helper role).
pub fn shell_executable(install: &Path) -> Option<PathBuf> {
    let desktop = install.join("desktop").join("SummriseDesktop.exe");
    if desktop.is_file() {
        return Some(desktop);
    }
    let shell = install.join("summrise-shell.exe");
    if shell.is_file() {
        return Some(shell);
    }
    None
}

/// Where the per-user helper lives: the install root, beside `summrise-shell.exe` (the NSIS
/// payload's layout, and the same `../summrise-helper.exe` the Electron host resolved from its
/// own `desktop\` directory). The helper is the native child the device's screen and visible-
/// browser capabilities register through; `--start-shell` starts it in the user's session so the
/// capability does not depend on the Electron shell having been the surface that launched it.
pub fn helper_executable(install: &Path) -> Option<PathBuf> {
    let helper = install.join("summrise-helper.exe");
    if helper.is_file() {
        return Some(helper);
    }
    None
}

/// Whether `--start-shell` should start the helper in one session: only when the payload carries
/// it and no helper is already running there. Re-running install-time start-shell (or a second
/// sign-in path racing the first) must not stack helpers; the helper's own named lease refuses a
/// second live owner, but the launcher does not spend a spawn to learn that.
pub fn helper_should_start(installed: bool, already_running: bool) -> bool {
    installed && !already_running
}

/// Whether `--start-shell` starts the per-user helper for the selected surface. The Electron host
/// owns its helper (`helper-host` is the sole starter/owner when the desktop payload is the
/// surface); only the Rust fallback still needs the launcher to start it, when it is installed and
/// none is already running in the session.
pub fn launcher_starts_helper(
    desktop_surface: bool,
    helper_installed: bool,
    already_running: bool,
) -> bool {
    !desktop_surface && helper_installed && !already_running
}

#[cfg(test)]
mod session_tests {
    use super::session_can_start_shell;

    #[test]
    fn a_disconnected_user_session_can_host_the_tray() {
        // WTSActive, WTSConnected, WTSDisconnected: a signed-in user, with or without a client.
        assert!(session_can_start_shell(0));
        assert!(session_can_start_shell(1));
        assert!(session_can_start_shell(4));
        // WTSListen (6), WTSDown (8), WTSIdle (5): no user to show an icon to.
        assert!(!session_can_start_shell(6));
        assert!(!session_can_start_shell(8));
        assert!(!session_can_start_shell(5));
    }
}

#[cfg(test)]
mod shell_executable_tests {
    use super::{launcher_starts_helper, shell_executable};
    use std::fs;
    use std::path::{Path, PathBuf};

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("summrise-launch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    #[test]
    fn the_installed_desktop_app_wins_over_the_rust_shell() {
        let dir = scratch("desktop");
        touch(&dir.join("desktop").join("SummriseDesktop.exe"));
        touch(&dir.join("summrise-shell.exe"));
        assert_eq!(
            shell_executable(&dir),
            Some(dir.join("desktop").join("SummriseDesktop.exe")),
            "the Electron surface wins when both payloads are installed"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_rust_shell_is_the_fallback_when_the_desktop_payload_is_absent() {
        let dir = scratch("shell");
        touch(&dir.join("summrise-shell.exe"));
        assert_eq!(
            shell_executable(&dir),
            Some(dir.join("summrise-shell.exe")),
            "the Rust shell remains the P1 fallback"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_desktop_directory_without_the_executable_falls_back_to_the_rust_shell() {
        let dir = scratch("empty-desktop");
        fs::create_dir_all(dir.join("desktop")).unwrap();
        touch(&dir.join("summrise-shell.exe"));
        assert_eq!(
            shell_executable(&dir),
            Some(dir.join("summrise-shell.exe")),
            "an empty desktop directory is not a surface; the fallback runs"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_payload_is_no_shell() {
        let dir = scratch("empty");
        assert_eq!(shell_executable(&dir), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_launcher_starts_the_helper_only_for_the_rust_fallback() {
        let table = [
            // desktop surface: never the launcher's helper, whatever is installed/running
            ((true, true, false), false),
            ((true, true, true), false),
            ((true, false, false), false),
            // Rust fallback: only when installed and none is already running
            ((false, true, false), true),
            ((false, true, true), false),
            ((false, false, false), false),
            ((false, false, true), false),
        ];
        for ((desktop_surface, helper_installed, already_running), expected) in table {
            assert_eq!(
                launcher_starts_helper(desktop_surface, helper_installed, already_running),
                expected,
                "desktop={desktop_surface} installed={helper_installed} running={already_running}"
            );
        }
    }
}

#[cfg(test)]
mod helper_executable_tests {
    use super::{helper_executable, helper_should_start};
    use std::fs;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("summrise-launch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_helper_is_resolved_at_the_install_root() {
        let dir = scratch("helper");
        assert_eq!(helper_executable(&dir), None);
        fs::write(dir.join("summrise-helper.exe"), b"x").unwrap();
        assert_eq!(
            helper_executable(&dir),
            Some(dir.join("summrise-helper.exe"))
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_helper_starts_only_when_installed_and_not_already_running() {
        assert!(helper_should_start(true, false));
        assert!(!helper_should_start(true, true));
        assert!(!helper_should_start(false, false));
        assert!(!helper_should_start(false, true));
    }
}
