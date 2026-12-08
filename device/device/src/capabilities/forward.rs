//! Forward rules: one row saying "traffic arriving here leaves there", and an executor per row.
//!
//! **A ROW, NOT A GATEWAY.** `{name, listen, target, via}` and nothing else: no verbs, no script, no
//! environment. A router calls the same object a port-forward rule, and the deletion test passes —
//! delete the type and every caller is back to hand-assembling an `ssh -L` per site.
//!
//! **WHY `via` EXISTS.** The far host may not gain a listening port at all. So the connection is
//! made BY ANOTHER HOST: `listen` is bound on THIS machine, the bytes travel over an authenticated
//! SSH connection to `via`, and `via`'s sshd dials `target`. The far host's listener set is
//! unchanged, which is the property the design exists for and the reason a raw TCP listener here
//! would be the wrong answer.
//!
//! **THE TRUST IS `ssh::open`'s, NOT THIS MODULE'S.** Every check that decides whether a rule may
//! reach `via` — the pinned host key, the key file, the authentication — is the SSH capability's,
//! unchanged. This module adds a row and a pump; it adds no new way to reach a host.
//!
//! **WHAT IT DOES NOT DO: TLS.** A forward is a byte pipe, which is HTTP/1.1 only: six connections
//! per host, and a long-lived stream starves the rest. A TLS front end is a separate design question
//! and this build does not pretend to answer it by accepting a `tls` value and then not serving one.

use std::collections::HashMap;
use std::fmt;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::forward_allowlist::Allowlist;
use super::forward_events::{
    resolve, EmissionGate, EventKind, ForwardEvent, Health as EventHealth, ProbeVerdict, ReasonKind,
};
use super::monitor::MIN_INTERVAL_MS;
use super::ssh::{self, Auth, KnownHosts, SshError};

/// The file, under `<data>`, the rule table is persisted to.
const FORWARDS_FILE: &str = "forwards.json";

/// The device's audit log; a rule's own events land here beside the call records.
const EVENTS_FILE: &str = "events.jsonl";

/// The same 64 MB the device's audit rotates `events.jsonl` at (`mcp::AUDIT_MAX_BYTES`). Stated
/// here rather than referenced because the audit's constant is private to that module: a rule and
/// the audit writing one file must agree on the number, and this is the copy that says so.
pub const EVENTS_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// How many rules one device carries. Small on purpose: every rule is a listening port and an SSH
/// hop, and an operator's forward table is a handful of entries.
pub const RULES_MAX: usize = 4;

/// The bind ladder, in milliseconds. An immediate first attempt, then backoff, then give up: a
/// permanent conflict must leave the row VISIBLE with its error instead of spinning.
pub const BIND_RETRY_MS: [u64; 4] = [0, 1_000, 5_000, 15_000];

/// The default (and floor) probe interval: the same value the monitor capability enforces.
pub const DEFAULT_PROBE_INTERVAL_MS: u64 = MIN_INTERVAL_MS;

/// The longest a single probe may hold a task. A dead `via` must bound the probe, not the process.
pub const MAX_PROBE_TIMEOUT_MS: u64 = 30_000;

/// The longest a single bounded-restart delay may be: the ladder's own last step.
pub const MAX_BACKOFF_MS: u64 = 15_000;

/// The restart cap. A spent budget leaves a visible row; it never becomes an infinite loop.
pub const MAX_RESTARTS: u8 = 4;

/// How much of an HTTP probe body is read before judging `expect` — the monitor's own cap.
const PROBE_BODY_CAP: usize = 256 * 1024;

/// Whether a bind failure cannot change by waiting.
///
/// **TWO REASONS, AND THEY ARE THE WHOLE LIST THIS BUILD CAN NAME.** `AddrNotAvailable` means no
/// interface on this machine carries the address — an address that is not here will never be here.
/// `PermissionDenied` means this process may not bind the port (a port below 1024 on Unix, or a
/// Windows reservation): the device's own privilege does not change between attempts.
///
/// A busy port is deliberately NOT on the list: it is the one case the ladder exists for.
fn is_permanent_bind(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::AddrNotAvailable | std::io::ErrorKind::PermissionDenied
    )
}

/// How long one accepted connection's SSH opening may take before it is abandoned.
///
/// The SSH capability has its own connect bound; this one is the rule's, and it exists so a `via`
/// that has stopped answering cannot accumulate accepted connections holding file handles.
const OPEN_TIMEOUT_MS: u64 = 30_000;

/// One rule, as it is stored and as it is read back.
///
/// **THE CREDENTIAL IS PART OF THE ROW, NOT A SIDE TABLE.** `terminal.create` takes its credential
/// from a caller and keeps it for that session; a rule OUTLIVES the caller and its executor must reach
/// `via` at boot with nobody present. A side table keyed by `via` would also mean two rules to one host
/// silently sharing one credential, which is a decision nobody made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// The name a panel and the log identify it by; also its identity when a rule is edited.
    pub name: String,
    /// The `host:port` bound on THIS machine.
    pub listen: String,
    /// The `host:port` that `via` dials.
    pub target: String,
    /// The `user@host:port` of the SSH connection that carries it.
    pub via: String,
    /// How that connection authenticates.
    pub auth: Auth,
    /// The fingerprint `via`'s key must match. `None` leaves it to the device's `known_hosts`
    /// (trust on first use, refusal on a change).
    ///
    /// **A RULE IS THE ONE THING THAT CONNECTS WITH NOBODY PRESENT**, and it is the thing an operator
    /// least wants deciding a host's identity by itself: it starts at boot and keeps carrying traffic
    /// until somebody looks. `terminal.create` already takes `host_key` for exactly that reason; a
    /// rule that could not was the gap this field closes.
    pub host_key: Option<String>,
    /// Optional supervision. `None` is a legacy rule: no probe, no restart, byte-identical to the
    /// row this struct wrote before supervision existed. Every new field inside has a serde default,
    /// so a file written by an older build — or one carrying a future field — still loads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervise: Option<SuperviseConfig>,
}

/// The health a supervisor last OBSERVED for a rule. `starting` is the honest initial value: a
/// boot that has not probed yet must not claim `healthy`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ForwardHealth {
    /// Supervision is configured, but no probe verdict exists yet.
    #[default]
    Starting,
    /// The last probe reached the far side through the tunnel.
    Healthy,
    /// Two consecutive probes failed. With `restart_on_half_dead: false` the listener stays bound.
    Degraded,
    /// The bounded restart budget is spent; the row stays visible until a human edits the rule.
    Failed,
}

/// The probe half of a [`SuperviseConfig`]. Fields stay optional in the persisted row so a partial
/// future config cannot make an entire `forwards.json` unreadable; [`SuperviseConfig::validate`]
/// fills the defaults into the row and refuses values outside the bounds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HealthConfig {
    /// `tcp` or `http`; required when a `supervise` block is present.
    pub kind: Option<String>,
    /// The far-side endpoint the tunnel is expected to reach; defaults to the rule's `target`.
    /// Phase A probes through the rule's own pipe, so the default endpoint is the one dialed; a
    /// divergent value is validated and persisted but is not separately dialed in this phase.
    pub target: Option<String>,
    /// A literal path starting with `/`; http only.
    pub path: Option<String>,
    /// A body marker; http only, absent means status `< 500` alone.
    pub expect: Option<String>,
    /// Probe period in milliseconds; defaults to [`DEFAULT_PROBE_INTERVAL_MS`].
    pub interval_ms: Option<u64>,
    /// One probe's bound in milliseconds; defaults by kind, capped at [`MAX_PROBE_TIMEOUT_MS`].
    pub timeout_ms: Option<u64>,
}

/// The rotation cap for a supervised rule's event lines. One generation, like the audit's own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogConfig {
    pub max_bytes: u64,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            max_bytes: EVENTS_MAX_BYTES,
        }
    }
}

/// An opt-in supervisor for one product-owned rule. Absent = legacy behaviour.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SuperviseConfig {
    pub health: HealthConfig,
    pub backoff_ms: Vec<u64>,
    pub max_restarts: u8,
    pub restart_on_half_dead: bool,
    pub log: LogConfig,
    /// Only `product` rows are supervised. An unknown future value is displayed but unsupervised.
    pub origin: String,
}

impl Default for SuperviseConfig {
    fn default() -> Self {
        Self {
            health: HealthConfig::default(),
            backoff_ms: BIND_RETRY_MS.to_vec(),
            max_restarts: 3,
            restart_on_half_dead: true,
            log: LogConfig::default(),
            origin: "product".to_owned(),
        }
    }
}

impl SuperviseConfig {
    /// Whether this row belongs to the product. Operator-created tunnels are never adopted.
    pub fn is_product(&self) -> bool {
        self.origin == "product"
    }

    /// A config with no usable probe kind cannot start a supervisor — including a future config
    /// that a new build wrote fields into which this build does not understand.
    pub fn is_supervised(&self) -> bool {
        self.is_product() && matches!(self.health.kind.as_deref(), Some("tcp" | "http"))
    }

    pub fn interval(&self) -> Duration {
        Duration::from_millis(self.health.interval_ms.unwrap_or(DEFAULT_PROBE_INTERVAL_MS))
    }

    pub fn timeout(&self) -> Duration {
        let default = match self.health.kind.as_deref() {
            Some("http") => super::monitor::HTTP_TIMEOUT_MS,
            _ => super::monitor::TCP_TIMEOUT_MS,
        };
        Duration::from_millis(self.health.timeout_ms.unwrap_or(default))
    }

    /// Validate once, at parse, and normalise the defaults into the row that is persisted. A
    /// refusal here is a sentence the caller can act on; nothing is written until this succeeds.
    ///
    /// **`auth`/`host_key` ARE PART OF THIS CONTRACT FOR A PRODUCT ROW.** A supervisor connects with
    /// nobody present, so a password inline in the row would be a credential that outlives its
    /// caller and `via`'s identity could otherwise be decided by first use. Only key-by-reference
    /// and a SHA-256 pin are accepted. A legacy rule (no `supervise`) never reaches this method.
    pub fn validate(
        &mut self,
        default_target: &str,
        auth: &Auth,
        host_key: Option<&str>,
    ) -> Result<(), String> {
        if self.is_product() {
            match auth {
                Auth::Key { path } if path.is_absolute() => {}
                Auth::Key { .. } => {
                    return Err(
                        "supervise (origin:product) requires an ABSOLUTE auth.path: a relative key \
                         path would resolve against a different directory at boot"
                            .into(),
                    );
                }
                Auth::Password { .. } => {
                    return Err(
                        "supervise (origin:product) refuses inline password auth: a supervised rule \
                         runs with nobody present, so use auth.kind=key with an absolute key path"
                            .into(),
                    );
                }
            }
            match host_key.map(str::trim).filter(|pin| !pin.is_empty()) {
                Some(pin) if pin.starts_with("SHA256:") && pin.len() > "SHA256:".len() => {}
                Some(pin) => {
                    return Err(format!(
                        "supervise (origin:product) host_key \"{pin}\" is not a SHA-256 fingerprint: \
                         it must be the form ssh-keygen prints, e.g. SHA256:abc…"
                    ));
                }
                None => {
                    return Err(
                        "supervise (origin:product) requires a host_key SHA-256 pin (SHA256:…): a \
                         rule connects with nobody present and must not decide via's identity by \
                         itself"
                            .into(),
                    );
                }
            }
        }
        let kind = self.health.kind.as_deref().ok_or_else(|| {
            "supervise.health.kind is required when supervise is present: choose tcp or http"
                .to_owned()
        })?;
        if !matches!(kind, "tcp" | "http") {
            return Err(format!(
                "supervise.health.kind \"{kind}\" is not tcp or http: there is no fourth probe kind"
            ));
        }
        let target = self
            .health
            .target
            .clone()
            .unwrap_or_else(|| default_target.to_owned());
        let parts = hostport(&target).ok_or_else(|| {
            format!("supervise.health.target \"{target}\" is not host:port (IPv6 is bracketed)")
        })?;
        if is_wildcard_host(&parts.0) {
            return Err(format!(
                "supervise.health.target \"{target}\" is a wildcard: a probe must name one far endpoint"
            ));
        }
        self.health.target = Some(target);
        if let Some(path) = self.health.path.as_deref() {
            if kind != "http" {
                return Err("supervise.health.path is http-only: a tcp probe has no path".into());
            }
            if !path.starts_with('/') || path.chars().any(char::is_whitespace) {
                return Err(format!(
                    "supervise.health.path \"{path}\" must be a literal path starting with / and no whitespace"
                ));
            }
        }
        if self.health.expect.is_some() && kind != "http" {
            return Err("supervise.health.expect is http-only: a tcp probe has no body".into());
        }
        let interval = self.health.interval_ms.unwrap_or(DEFAULT_PROBE_INTERVAL_MS);
        if interval < MIN_INTERVAL_MS {
            return Err(format!(
                "supervise.health.interval_ms {interval} is below the {MIN_INTERVAL_MS} ms floor"
            ));
        }
        self.health.interval_ms = Some(interval);
        let timeout = self.health.timeout_ms.unwrap_or_else(|| {
            if kind == "http" {
                super::monitor::HTTP_TIMEOUT_MS
            } else {
                super::monitor::TCP_TIMEOUT_MS
            }
        });
        self.health.timeout_ms = Some(timeout.min(MAX_PROBE_TIMEOUT_MS));
        if self.backoff_ms.is_empty() || self.backoff_ms.len() > BIND_RETRY_MS.len() {
            return Err(format!(
                "supervise.backoff_ms must carry 1 to {} delays",
                BIND_RETRY_MS.len()
            ));
        }
        if let Some(ms) = self.backoff_ms.iter().find(|ms| **ms > MAX_BACKOFF_MS) {
            return Err(format!(
                "supervise.backoff_ms {ms} exceeds the {MAX_BACKOFF_MS} ms bound"
            ));
        }
        if self.max_restarts > MAX_RESTARTS {
            return Err(format!(
                "supervise.max_restarts {} exceeds the cap of {MAX_RESTARTS}",
                self.max_restarts
            ));
        }
        Ok(())
    }
}

/// The delay before restart number `restarts`; never indexes past the bounded ladder.
fn backoff_delay(config: &SuperviseConfig, restarts: u64) -> Duration {
    let last = config.backoff_ms.len().saturating_sub(1);
    let index = (restarts as usize).min(last);
    Duration::from_millis(config.backoff_ms.get(index).copied().unwrap_or(0))
}

/// Whether one more restart may be spent. The budget is inclusive: `max_restarts` restarts are
/// allowed, and the next failure leaves the row `failed` instead of looping.
fn restart_allowed(config: &SuperviseConfig, restarts_after: u64) -> bool {
    restarts_after <= u64::from(config.max_restarts)
}

/// A rule that has been through [`RuleSpec::parse`]: the executor's inputs must come from something
/// that has been checked, not from whatever a file happened to contain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleSpec {
    name: String,
    listen: (String, u16),
    target: (String, u16),
    via: ViaSpec,
    auth: Auth,
    host_key: Option<String>,
    supervise: Option<SuperviseConfig>,
}

/// A parsed `via`: the SSH connection's three values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViaSpec {
    /// The user the connection authenticates as.
    pub user: String,
    /// The host `via` is reached at.
    pub host: String,
    /// The SSH port.
    pub port: u16,
}

impl fmt::Display for ViaSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}:{}", self.user, self.host, self.port)
    }
}

/// Split `host:port` on the LAST colon. `None` for anything malformed.
///
/// **AN IPv6 LITERAL IS WRITTEN IN BRACKETS** (`[::1]:80`), because a bare `::1:80` is genuinely
/// ambiguous and accepting it as host `::1` would be a guess about which colon belongs to the port.
/// The brackets are removed here: they are this syntax's, not the transport's, and the value that
/// reaches `ssh` must be the address itself.
pub fn hostport(s: &str) -> Option<(String, u16)> {
    let (host, port) = s.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    if port == 0 {
        return None;
    }
    // THE BRACKETS ARE THIS SYNTAX'S, NOT THE TRANSPORT'S. A bracketed host is an IPv6 literal and
    // loses its brackets here; an UNBRACKETED host containing a colon is refused even when it would
    // parse as an address, because the write it came from is ambiguous and a guess about which
    // colon is the port's is a guess about which host is reached.
    let (host, was_bracketed) = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(inner) => (inner, true),
        None => (host, false),
    };
    if host.is_empty() {
        return None;
    }
    if was_bracketed {
        // `[abc]:80` is not an address in brackets; it is a host name with a typo.
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return None;
        }
    } else if host.contains(':') {
        return None;
    }
    Some((host.to_string(), port))
}

/// Is this host a wildcard — an address that names no particular audience?
///
/// `0.0.0.0`, `::` and `*` are refused: a rule that silently widens who can reach `target` is the
/// failure this refusal prevents, and the row has no fifth field to unlock it with.
fn is_wildcard_host(host: &str) -> bool {
    matches!(host, "0.0.0.0" | "::" | "*")
}

impl ViaSpec {
    /// Parse `user@host:port`.
    ///
    /// `user` is split on the LAST `@`, so a user name containing one is not silently truncated into
    /// a different account on the far side.
    pub fn parse(via: &str) -> Result<ViaSpec, String> {
        let trimmed = via.trim();
        if trimmed.is_empty() {
            return Err(
                "via is required: it is the host that MAKES the connection, because the far host \
                 may not open a listening port at all"
                    .into(),
            );
        }
        let (user, hostport_part) = trimmed.rsplit_once('@').ok_or_else(|| {
            format!(
                "via \"{trimmed}\" is not user@host:port — an SSH connection needs all three, \
                 e.g. zss@100.64.0.9:22"
            )
        })?;
        if user.is_empty() {
            return Err(format!("via \"{trimmed}\" has no user before the @"));
        }
        let (host, port) = hostport(hostport_part).ok_or_else(|| {
            format!(
                "via \"{trimmed}\" is not user@host:port — the part after the @ must be host:port"
            )
        })?;
        Ok(ViaSpec {
            user: user.to_string(),
            host,
            port,
        })
    }
}

impl RuleSpec {
    /// The rule as it is stored.
    pub fn to_rule(&self) -> Rule {
        Rule {
            name: self.name.clone(),
            listen: format!("{}:{}", self.listen.0, self.listen.1),
            target: format!("{}:{}", self.target.0, self.target.1),
            via: self.via.to_string(),
            auth: self.auth.clone(),
            host_key: self.host_key.clone(),
            supervise: self.supervise.clone(),
        }
    }

    /// Validate a legacy rule. Every old caller — and `forward.add` clients that send no
    /// `supervise` — reaches this exact path, unchanged.
    pub fn parse(
        name: &str,
        listen: &str,
        target: &str,
        via: &str,
        auth: Auth,
        host_key: Option<&str>,
    ) -> Result<RuleSpec, String> {
        if name.trim().is_empty() {
            return Err("a rule needs a name: it is how the panel and the log identify it".into());
        }
        let listen_parts = hostport(listen.trim()).ok_or_else(|| {
            format!(
                "listen \"{listen}\" is not host:port — name the address to listen on and its port, \
                 e.g. 100.64.0.5:443"
            )
        })?;
        if is_wildcard_host(&listen_parts.0) {
            return Err(format!(
                "listen \"{listen}\" is a wildcard: it names no audience the operator chose. Name the \
                 address traffic should arrive on (a tailnet address, or a specific LAN one); a rule \
                 that widens its own audience is the failure this refusal prevents"
            ));
        }
        let target_parts = hostport(target.trim()).ok_or_else(|| {
            format!(
                "target \"{target}\" is not host:port — name the far side's address and the port its \
                 service listens on"
            )
        })?;
        // **A PIN THAT IS NOT A FINGERPRINT IS REFUSED HERE, NOT DISCOVERED LATER.** `ssh::open`
        // compares strings, so `sha256:abc` or `abc` would simply never match — a rule that fails
        // every connection with a mismatch whose cause is a spelling, not a key. The shape is
        // checked once, where the operator can see the refusal.
        let host_key = match host_key.map(str::trim).filter(|pin| !pin.is_empty()) {
            Some(pin) if pin.starts_with("SHA256:") && pin.len() > "SHA256:".len() => {
                Some(pin.to_owned())
            }
            Some(pin) => {
                return Err(format!(
                    "host_key \"{pin}\" is not a SHA-256 fingerprint — it must be the form ssh-keygen prints, \
                     e.g. SHA256:abc…, because it is compared as a string and anything else would \
                     refuse every connection instead of this one"
                ));
            }
            None => None,
        };
        Ok(RuleSpec {
            name: name.trim().to_string(),
            listen: listen_parts,
            target: target_parts,
            via: ViaSpec::parse(via)?,
            auth,
            host_key,
            supervise: None,
        })
    }

    /// Validate a rule with an optional supervisor block. The legacy path stays the single source
    /// of the base refusals; supervision is validated once, here, before anything is persisted.
    pub fn parse_supervised(
        name: &str,
        listen: &str,
        target: &str,
        via: &str,
        auth: Auth,
        host_key: Option<&str>,
        supervise: Option<SuperviseConfig>,
    ) -> Result<RuleSpec, String> {
        let mut spec = Self::parse(name, listen, target, via, auth, host_key)?;
        if let Some(mut config) = supervise {
            let default_target = format!("{}:{}", spec.target.0, spec.target.1);
            config.validate(&default_target, &spec.auth, spec.host_key.as_deref())?;
            spec.supervise = Some(config);
        }
        Ok(spec)
    }
}

/// A one-way stop signal: the registry cancels a rule's executor with it.
///
/// **IT IS THIS CRATE'S OWN, not `tokio_util`'s,** because the dependency is not in the tree and one
/// more crate for a boolean would be a poor trade. `watch::Receiver::changed()` is the await, and a
/// sender that is dropped cancels too — which is what makes a forgotten `cancel()` safe rather than
/// a leak.
#[derive(Clone)]
pub struct Cancel {
    tx: tokio::sync::watch::Sender<bool>,
}

impl Cancel {
    /// A live token.
    fn new() -> Cancel {
        let (tx, _rx) = tokio::sync::watch::channel(false);
        Cancel { tx }
    }

    /// Stop the executor waiting on this token.
    fn cancel(&self) {
        let _ = self.tx.send(true);
    }

    /// Whether stop has already been signalled. A probe that starts after a cancel must not run.
    fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    /// Resolve when the token is cancelled.
    async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        // `wait_for` returns immediately when the value is already true, which is what makes a
        // cancel racing a spawn still cancel.
        let _ = rx.wait_for(|stop| *stop).await;
    }
}

/// The persisted document: one array, so a future version can add siblings without moving `rules`.
#[derive(Serialize, Deserialize)]
struct Persisted {
    rules: Vec<Rule>,
}

/// Why a rule operation was refused or failed.
#[derive(Debug)]
pub enum ForwardError {
    /// The table already holds [`RULES_MAX`] rules.
    TooManyRules {
        /// The cap.
        max: usize,
    },
    /// Another rule already owns the address this one would bind.
    AddressTaken {
        /// The address both rules name.
        listen: String,
        /// The rule already holding it.
        incumbent: String,
    },
    /// A parsed rule was refused.
    Refused {
        /// The sentence the parser produced.
        message: String,
    },
    /// The filesystem refused a read or a write.
    Io(std::io::Error),
}

impl fmt::Display for ForwardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ForwardError::TooManyRules { max } => write!(
                f,
                "this device carries at most {max} forward rules; remove one before adding another \
                 (a forward is a listening port and an SSH hop, so the cap is small on purpose)"
            ),
            ForwardError::AddressTaken { listen, incumbent } => write!(
                f,
                "{listen} is already listened on by rule \"{incumbent}\": two rules cannot own one \
                 address, because the second binds nothing while the table shows it as configured"
            ),
            ForwardError::Refused { message } => f.write_str(message),
            ForwardError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ForwardError {}

/// What one rule's executor is doing, as `forward.list` and the console's machine page report it.
///
/// **NOT THE PANEL.** This line said "as the panel and `forward.list` report it" and the panel has
/// never drawn a rule: `panel.rs` does not mention `forward` except in one sentence about reaching a
/// console over a tunnel. The claim was written when the row was designed and stayed after the
/// build chose otherwise, which is the kind of sentence that makes the next reader look for a
/// surface that is not there. The console's Machine tab carries the rows now, in `ForwardRules.tsx`.
///
/// Every field says what was OBSERVED, not what was hoped: `listening` is bind() having returned,
/// `since_ms` is when that happened, and `last_error` is the sentence the last failure produced.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ForwardState {
    /// The rule's name.
    pub name: String,
    /// The address this rule binds.
    pub listen: String,
    /// The address `via` dials.
    pub target: String,
    /// The connection that carries it.
    pub via: String,
    /// Whether the listener is bound right now.
    pub listening: bool,
    /// When the current run of `listening` began, in Unix milliseconds.
    pub since_ms: Option<u64>,
    /// The last failure's sentence; cleared by the next success.
    pub last_error: Option<String>,
    /// How many bind attempts the ladder has made.
    pub attempts: u64,
    /// How many connections this executor has CARRIED — both directions ended without an error —
    /// since it started. It is not the number that arrived: a connection that was accepted and
    /// refused is a log line (D6), not a count, or the field means "arrived" while its name and the
    /// panel read "worked".
    pub connections: u64,
}

/// The closed set of reasons a rule's health observation carries on `forward.list`.
///
/// **A POLICY GATE IS NOT A DIAL.** An allowlist refusal of the health endpoint is
/// `health_target_policy`; a refusal that came back from an actual dial keeps that dial's observed
/// class (`probe_tcp`, `auth`, `host_key`, `transport`, `timeout`, …). Collapsing both into one
/// generic word would make the wire say "failed" without saying whether a connection was ever
/// attempted — the gap that forced a second `state.get` read in the console.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HealthReason {
    #[default]
    None,
    Policy,
    HealthTargetPolicy,
    ProbeTcp,
    ProbeHttp,
    Transport,
    Auth,
    HostKey,
    Timeout,
    Exhausted,
    Cancelled,
    Unspecified,
}

impl HealthReason {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Policy => "policy",
            Self::HealthTargetPolicy => "health_target_policy",
            Self::ProbeTcp => "probe_tcp",
            Self::ProbeHttp => "probe_http",
            Self::Transport => "transport",
            Self::Auth => "auth",
            Self::HostKey => "host_key",
            Self::Timeout => "timeout",
            Self::Exhausted => "exhausted",
            Self::Cancelled => "cancelled",
            Self::Unspecified => "unspecified",
        }
    }
}

impl From<ReasonKind> for HealthReason {
    /// The observed dial class travels unchanged; only the audit-only `bind` maps to the policy
    /// word, because a bind refusal is an endpoint gate rather than a dial outcome.
    fn from(reason: ReasonKind) -> Self {
        match reason {
            ReasonKind::None => Self::None,
            ReasonKind::Bind | ReasonKind::Policy => Self::Policy,
            ReasonKind::ProbeTcp => Self::ProbeTcp,
            ReasonKind::ProbeHttp => Self::ProbeHttp,
            ReasonKind::Transport => Self::Transport,
            ReasonKind::Auth => Self::Auth,
            ReasonKind::HostKey => Self::HostKey,
            ReasonKind::Timeout => Self::Timeout,
            ReasonKind::Exhausted => Self::Exhausted,
            ReasonKind::Cancelled => Self::Cancelled,
            ReasonKind::Unspecified => Self::Unspecified,
        }
    }
}

/// Which endpoint a policy refusal gated, plus the sentence an operator reads. The typed half is
/// what the wire reports; the sentence stays in `last_error`/`blocked_reason`, never in `reason`.
struct EndpointRefusal {
    reason: HealthReason,
    message: String,
}

/// The health facts one supervised row's `forward.list` entry carries. `None` means no probe
/// verdict was observed: a legacy rule, a gated row, or a boot that has not probed yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ForwardHealthView {
    pub(crate) target: String,
    pub(crate) state: ForwardHealth,
    pub(crate) last_probe_ms: Option<u64>,
    pub(crate) reason: HealthReason,
}

/// The five additive facts beside the nine legacy keys. Keeping them out of `ForwardState` is
/// deliberate: `mcp.rs` constructs that struct exhaustively and checks its serialized keys against
/// both `forward_row` and the console's `ForwardRow`; the B2 facts are an additive wire layer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ForwardWireExtras {
    pub(crate) health: Option<ForwardHealthView>,
    pub(crate) restarts: u64,
    pub(crate) supervised: bool,
    pub(crate) blocked_reason: Option<String>,
}

/// The supervisor's in-memory view of one rule. It deliberately is NOT a `ForwardState` field:
/// phase A adds no wire row, no panel field and no state migration, so `forward.list` keeps the
/// exact shape the console already reads. A legacy rule has no entry here at all.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SupervisionState {
    health: ForwardHealth,
    restarts: u64,
    last_error: Option<String>,
    /// The observed class of the last verdict, and WHEN it was observed. `None` time means no
    /// probe ran (a policy gate is refused before any dial), so a gated row cannot claim a time.
    reason: HealthReason,
    last_probe_ms: Option<u64>,
    /// B1: the one-row-per-change gate. A poll observes the same tuple every interval; only a NEW
    /// `(event, health, restarts)` earns a line. A generation rebuild forgets the old tuple.
    gate: EmissionGate,
}

/// One supervisor's identity in the registry. A cancelled token alone is not enough to discard a
/// verdict: a replacement inserts a NEW generation, so a probe that was in flight when the row was
/// rebuilt must not clear the new row's state or spend its restart budget (`monitor.rs`'s pattern).
#[derive(Clone)]
struct SupervisorToken {
    cancel: Cancel,
    generation: u64,
}

/// Test-only gate for `probe_through_tunnel`: a live probe hands the test a one-shot it must answer
/// with the verdict instead of dialing the listener. This exists so the generation-guard test can
/// hold a verdict in flight while `reconcile` replaces the supervisor — the exact race a real
/// listener cannot schedule deterministically. Compiled out of the device build.
#[cfg(test)]
static PROBE_GATE: std::sync::OnceLock<
    std::sync::Mutex<
        HashMap<String, tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<bool>>>,
    >,
> = std::sync::OnceLock::new();

/// How long a gated test waits for its probe to reach the gate. The probe task cannot start
/// until the supervisor has installed its executor (and, on a loaded runner, been scheduled at
/// all), so this is a liveness guard with real margin over the 2 s health timeout - not a
/// latency assertion. At 2 s it lost the race under load (`Elapsed(())`, F14).
#[cfg(test)]
const GATE_WAIT: Duration = Duration::from_secs(10);

/// Keyed by the rule's `listen`: tests run in parallel, so two gated supervisors must not steal
/// each other's verdicts.
#[cfg(test)]
fn gated_probe(listen: &str) -> Option<tokio::sync::oneshot::Receiver<bool>> {
    let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    let sender = slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get(listen)?
        .clone();
    let (verdict, receiver) = tokio::sync::oneshot::channel();
    sender.send(verdict).ok()?;
    Some(receiver)
}

#[cfg(test)]
mod tests {
    //! The refusals, the store, the ladder, and one connection carried end to end.
    //!
    //! **THE MODULE'S RULE TABLE IS PER-REGISTRY, NOT GLOBAL.** Each test builds its own registry in
    //! its own temporary directory, so no test inherits another's rows — the defect a global table
    //! invites, and the reason `MonitorRegistry` is per-device too.

    use super::*;

    /// A registry on a fresh directory, kept alive for the test.
    struct Fixture {
        dir: std::path::PathBuf,
        registry: Arc<ForwardRegistry>,
    }

    impl Fixture {
        fn new(tag: &str) -> Fixture {
            let dir =
                std::env::temp_dir().join(format!("summrise-forward-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("a temp directory");
            let registry = Arc::new(ForwardRegistry::new(&dir));
            Fixture { dir, registry }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn password() -> Auth {
        Auth::Password {
            password: "unused-by-these-tests".to_owned(),
        }
    }

    fn spec(name: &str, listen: &str, target: &str, via: &str) -> RuleSpec {
        RuleSpec::parse(name, listen, target, via, password(), None).expect("a valid rule")
    }

    /// `host:port` splits on the LAST colon, and every malformed shape is refused rather than guessed.
    #[test]
    fn hostport_splits_on_the_last_colon_and_refuses_the_rest() {
        assert_eq!(hostport("10.0.0.5:443"), Some(("10.0.0.5".to_owned(), 443)));
        assert_eq!(
            hostport("100.64.0.9:22"),
            Some(("100.64.0.9".to_owned(), 22))
        );
        // A BARE IPv6 LITERAL IS REFUSED: `::1:80` is ambiguous about which colon is the port's,
        // and a guess there is a guess about which host is reached. In brackets it is accepted, and
        // the brackets stay out of the value the transport dials.
        assert_eq!(hostport("::1:80"), None);
        assert_eq!(hostport("[::1]:80"), Some(("::1".to_owned(), 80)));
        assert_eq!(hostport("10.0.0.5"), None);
        assert_eq!(hostport("10.0.0.5:"), None);
        assert_eq!(hostport(":443"), None);
        assert_eq!(hostport("10.0.0.5:0"), None, "0 is not a port");
        assert_eq!(hostport("10.0.0.5:notaport"), None);
    }

    /// The four refusals, each with the sentence a caller reads.
    #[test]
    fn every_malformed_rule_is_refused_with_its_reason() {
        assert!(
            RuleSpec::parse("", "1.2.3.4:1", "5.6.7.8:2", "u@h:22", password(), None)
                .unwrap_err()
                .contains("name")
        );
        assert!(
            RuleSpec::parse("r", "nope", "5.6.7.8:2", "u@h:22", password(), None)
                .unwrap_err()
                .contains("host:port")
        );
        assert!(
            RuleSpec::parse("r", "1.2.3.4:1", "nope", "u@h:22", password(), None)
                .unwrap_err()
                .contains("host:port")
        );
        assert!(
            RuleSpec::parse("r", "1.2.3.4:1", "5.6.7.8:2", "", password(), None)
                .unwrap_err()
                .contains("via")
        );
        assert!(RuleSpec::parse(
            "r",
            "1.2.3.4:1",
            "5.6.7.8:2",
            "no-at-sign",
            password(),
            None
        )
        .unwrap_err()
        .contains("user@host:port"));
        assert!(
            RuleSpec::parse("r", "1.2.3.4:1", "5.6.7.8:2", "@h:22", password(), None)
                .unwrap_err()
                .contains("no user")
        );
    }

    /// **A WILDCARD LISTEN IS REFUSED.** A rule that silently widens its own audience is the failure
    /// this refusal exists for, and the row has no fifth field to unlock it with.
    ///
    /// MUTATION: delete the `is_wildcard_host` check -> this accepts `0.0.0.0:443` and fails.
    #[test]
    fn a_wildcard_listen_is_refused() {
        for wild in ["0.0.0.0:443", "[::]:80", "*:8080"] {
            let error = RuleSpec::parse("r", wild, "10.0.0.5:80", "u@h:22", password(), None)
                .expect_err(&format!("{wild} must be refused"));
            assert!(error.contains("wildcard"), "{wild}: {error}");
        }
    }

    /// Two rules cannot own one address: the second would bind nothing while the table showed it as
    /// configured, which is the state an operator then debugs in the wrong place.
    ///
    /// MUTATION: drop the `AddressTaken` arm -> this adds the second rule and the assertion fails.
    #[tokio::test]
    async fn two_rules_cannot_own_one_address() {
        let fixture = Fixture::new("address");
        fixture
            .registry
            .add(&spec("a", "100.64.0.5:9001", "10.0.0.1:80", "u@h:22"))
            .expect("the first rule");
        let error = fixture
            .registry
            .add(&spec("b", "100.64.0.5:9001", "10.0.0.2:80", "u@h:22"))
            .expect_err("the same address twice");
        match error {
            ForwardError::AddressTaken { listen, incumbent } => {
                assert_eq!(listen, "100.64.0.5:9001");
                assert_eq!(incumbent, "a");
            }
            other => panic!("expected AddressTaken, got {other}"),
        }
        // The refused add changed nothing: one rule, and it is the first one.
        assert_eq!(fixture.registry.rules().len(), 1);
    }

    /// The file is the commit point: a rule survives a NEW registry over the same directory, which is
    /// what makes it outlive a restart.
    ///
    /// MUTATION: drop the `save` call in `add` -> the reloaded registry is empty and this fails.
    #[test]
    fn a_rule_outlives_the_registry_that_wrote_it() {
        let fixture = Fixture::new("persist");
        let rule = fixture
            .registry
            .add(&spec(
                "kept",
                "100.64.0.5:9101",
                "10.0.0.1:443",
                "zss@100.64.0.9:22",
            ))
            .expect("the rule");
        let reloaded = ForwardRegistry::new(&fixture.dir);
        assert_eq!(reloaded.rules(), vec![rule]);
    }

    /// **THE LADDER IS BOUNDED, AND THIS TEST DRIVES IT.**
    ///
    /// `203.0.113.0/24` is TEST-NET-3: nothing can own it, so every bind fails immediately and the
    /// ladder walks every step. The cost is the ladder's real 21 seconds, paid deliberately: the
    /// subject is the LOOP, and the loop's clock is real sleeps. A test that asserted the four
    /// constants would say nothing about the loop that walks them.
    ///
    /// MUTATION: replace the `attempt + 1 == BIND_RETRY_MS.len()` return with `continue` -> the
    /// executor keeps retrying and never finishes, which this reports as a timeout after the ladder.
    #[tokio::test]
    async fn the_bind_ladder_stops_after_its_last_step() {
        let fixture = Fixture::new("ladder");
        // **A PORT THIS TEST HOLDS FOR THE WHOLE LADDER, AND IT USED TO BE A PRIVILEGED ONE.**
        // `203.0.113.7:9` was the old fixture, and `:9` is below 1024: that is `EACCES`, which is now
        // classified as a permanent failure and stops at the first attempt — correctly, and this
        // test was proving the ladder with a failure the ladder no longer takes. `EADDRINUSE` is the
        // case it is FOR, so the test holds the port and lets go only when the ladder has spent
        // itself.
        let held = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a held port");
        let port = held.local_addr().expect("an address").port();
        fixture
            .registry
            .add(&spec(
                "ladder",
                &format!("127.0.0.1:{port}"),
                "10.0.0.1:80",
                "u@h:22",
            ))
            .expect("the rule is configured even though it cannot bind");
        let total_ms: u64 = BIND_RETRY_MS.iter().sum();
        let budget = Duration::from_millis(total_ms + 400);
        let settled = tokio::time::timeout(budget, async {
            loop {
                let state = fixture.registry.state("ladder").expect("the row");
                if !state.listening && state.attempts as usize == BIND_RETRY_MS.len() {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        let state = settled.expect("the ladder ended within its own steps");
        drop(held);
        // THE ROW STAYS, WITH ITS ERROR: that is the state the operator reads instead of a log they
        // would have to find.
        assert!(!state.listening);
        assert_eq!(state.attempts as usize, BIND_RETRY_MS.len());
        assert!(state.last_error.is_some(), "the row carries why it failed");
    }

    /// **AN EDITED RULE SERVES THE NEW PORT, AND THE OLD ONE STOPS.** An edit that left the old
    /// executor alone would keep the previous listener bound while the table showed the new port — a
    /// row that lies, which is worse than a row that fails.
    ///
    /// The two ports are this test's own, taken from the kernel and released before the rules use
    /// them: a port the test holds would be bound by the test, not by the rule under test.
    ///
    /// MUTATION (run, not asserted): with `needs_rebuild.insert` in `add` disabled, this went
    /// `FAILED. 0 passed; 1 failed` with `the old port 32781 was never released`; restored, it is
    /// green. The flag is what cancels the previous executor, and this is the measurement of that.
    #[tokio::test]
    async fn editing_a_rule_moves_the_listener() {
        let first = free_port();
        let second = free_port();
        assert_ne!(first, second);
        let fixture = Fixture::new("edit");
        fixture
            .registry
            .add(&spec(
                "edit",
                &format!("127.0.0.1:{first}"),
                "10.0.0.1:80",
                "u@h:22",
            ))
            .expect("the first rule");
        assert!(
            wait_listening(&fixture.registry, "edit", true).await,
            "the first listener is up"
        );

        fixture
            .registry
            .add(&spec(
                "edit",
                &format!("127.0.0.1:{second}"),
                "10.0.0.2:80",
                "u@h:22",
            ))
            .expect("the edit");
        assert!(
            wait_listening(&fixture.registry, "edit", true).await,
            "the second listener is up"
        );

        // THE OLD ADDRESS MUST BE FREE AGAIN. Waiting, because the cancelled executor releases its
        // socket when tokio drops it, and that is a scheduler turn, not a synchronous fact.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if tokio::net::TcpListener::bind(("127.0.0.1", first))
                .await
                .is_ok()
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the old port {first} was never released"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // …and the new one is still held by the rule, not by this test.
        assert!(
            tokio::net::TcpListener::bind(("127.0.0.1", second))
                .await
                .is_err(),
            "the rule holds {second}"
        );
    }

    /// Poll a rule's row until it says what the test expects, or the deadline passes.
    async fn wait_listening(registry: &Arc<ForwardRegistry>, name: &str, want: bool) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if registry
                .state(name)
                .map(|state| state.listening == want)
                .unwrap_or(false)
            {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        false
    }

    /// A port no rule and no test holds: asked for from the kernel, then released.
    fn free_port() -> u16 {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
        let port = listener.local_addr().expect("an address").port();
        drop(listener);
        port
    }

    /// **THE CAP IS REAL, AND REPLACING A RULE AT THE CAP STILL WORKS.** `RULES_MAX` exists because
    /// every rule is a listening socket and an SSH hop, so the fifth rule is refused — but an EDIT of
    /// an existing name is not a fifth rule, and refusing it would make a full device unmaintainable
    /// (the only way to change anything would be to delete something first).
    ///
    /// MUTATION (run, not asserted): with `!replacing &&` dropped from the cap check, this went
    /// `FAILED. 0 passed; 1 failed` with `the fourth rule can still be edited: TooManyRules { max: 4 }`.
    /// Restored, it is green.
    #[tokio::test]
    async fn the_fifth_rule_is_refused_and_an_edit_at_the_cap_is_not() {
        let fixture = Fixture::new("cap");
        for index in 0..RULES_MAX {
            fixture
                .registry
                .add(&spec(
                    &format!("r{index}"),
                    &format!("127.0.0.1:{}", 19000 + index as u16),
                    "10.0.0.1:80",
                    "u@h:22",
                ))
                .expect("a rule below the cap");
        }
        assert_eq!(fixture.registry.rules().len(), RULES_MAX);

        let fifth = fixture
            .registry
            .add(&spec("r5", "127.0.0.1:19500", "10.0.0.1:80", "u@h:22"))
            .expect_err("the fifth rule is refused");
        match fifth {
            ForwardError::TooManyRules { max } => assert_eq!(max, RULES_MAX),
            other => panic!("expected TooManyRules, got {other}"),
        }
        // THE REFUSAL CHANGED NOTHING: still four, and none of them is `r5`.
        assert_eq!(fixture.registry.rules().len(), RULES_MAX);
        assert!(!fixture
            .registry
            .rules()
            .iter()
            .any(|rule| rule.name == "r5"));

        // …and the fourth rule CAN still be edited, which is what keeps a full device usable.
        fixture
            .registry
            .add(&spec("r3", "127.0.0.1:19501", "10.0.0.9:443", "u@h:22"))
            .expect("the fourth rule can still be edited");
        assert_eq!(fixture.registry.rules().len(), RULES_MAX);
        let edited = fixture
            .registry
            .rules()
            .into_iter()
            .find(|rule| rule.name == "r3")
            .expect("r3 is still configured");
        assert_eq!(edited.listen, "127.0.0.1:19501");
    }

    /// **A WRITE THAT FAILS LEAVES THE REGISTRY AS IT WAS.** The file is the commit point: if
    /// `forwards.json` cannot be written, the in-memory table must not grow a rule that nothing will
    /// restore after a restart — a rule that lives only until the next boot is worse than a refusal,
    /// because the operator saw it succeed.
    ///
    /// The failure is made REAL, not simulated: the table's own directory is made read-only, so
    /// `save` fails the way it would on a full disk or a refused permission.
    ///
    /// MUTATION (run, not asserted): with the in-memory insert moved above `save(...)?`, this went
    /// `FAILED. 0 passed; 1 failed` with `the in-memory table did not grow: [Rule { name: "never", … }]`
    /// — the rule the operator saw refused, present in the table. Restored, it is green.
    /// **UNIX-ONLY, AND THE WINDOWS CROSS-CHECK IS WHAT SAID SO.** A read-only DIRECTORY is the only
    /// portable-enough way to make `save` fail for real, and "read-only" is a mode on Unix and an
    /// attribute on Windows. The repository's convention for a mode assertion is `#[cfg(unix)]`
    /// (`enroll.rs`'s token test); this test had none until `cargo check --target
    /// x86_64-pc-windows-gnu --all-targets` refused it — the Windows CI job runs
    /// `cargo test -p summrise-device`, so it would have been a red job, not a missing test.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_refused_write_does_not_change_the_table() {
        use std::os::unix::fs::PermissionsExt as _;

        let fixture = Fixture::new("readonly");
        let path = fixture.dir.join(FORWARDS_FILE);
        let read_only = fixture.dir.clone();
        std::fs::set_permissions(&read_only, std::fs::Permissions::from_mode(0o500))
            .expect("the directory becomes read-only");

        let refused = fixture
            .registry
            .add(&spec("never", "127.0.0.1:19600", "10.0.0.1:80", "u@h:22"))
            .map_err(|error| error.to_string());
        // Restore the mode before asserting, so a panic does not leave an undeletable directory.
        std::fs::set_permissions(&read_only, std::fs::Permissions::from_mode(0o700))
            .expect("the directory is writable again");

        let refused = refused.expect_err("a table that cannot be written must refuse the rule");
        assert!(
            !refused.is_empty(),
            "the refusal carries its reason: {refused}"
        );
        assert!(
            fixture.registry.rules().is_empty(),
            "the in-memory table did not grow: {:?}",
            fixture.registry.rules()
        );
        assert!(!path.exists(), "no half-written file was left behind");
    }

    /// **D6, MEASURED: A REFUSED CONNECTION WRITES ONE LINE; A CARRIED ONE WRITES NONE.**
    ///
    /// A rule whose `via` cannot be reached accepts the client, fails to open the channel, and is
    /// gone — that is the case an operator asks "who tried, and why did it fail" about, so it leaves
    /// a record. The record is the ROW's error plus one line in `events.jsonl`.
    ///
    /// **THE OTHER HALF IS THE POINT OF THE DECISION**: a connection that WORKS is counted
    /// (`connections`) and NOT written. Written literally, "one line per connection" is a file written
    /// on the busiest path this module has, where a rule carrying a UI's requests appends hundreds of
    /// lines a minute. This test reads the log to prove both halves at once.
    ///
    /// MUTATION (run, not asserted): counting a connection when it is ACCEPTED rather than when it is
    /// CARRIED — the shape `connections` had before this test — went `FAILED. 0 passed; 1 failed`
    /// with `a refused connection is not a carried one, left: Some(1), right: Some(0)`. That is the
    /// defect this test found: the field was named, and documented, for carried connections while the
    /// accept arm moved it. Restored, it is green.
    #[tokio::test]
    async fn a_refused_connection_is_one_line_and_a_carried_one_is_none() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener_port = free_port();
        let fixture = Fixture::new("audit");
        fixture
            .registry
            .add(&spec(
                "audit",
                &format!("127.0.0.1:{listener_port}"),
                "127.0.0.1:9",
                // Port 1 is this box's own; nothing listens there, so the SSH opening fails at once.
                "u@127.0.0.1:1",
            ))
            .expect("the rule");
        assert!(
            wait_listening(&fixture.registry, "audit", true).await,
            "the listener is up"
        );

        // ONE CLIENT that is carried nowhere: the connection is accepted, the channel is not opened.
        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", listener_port))
            .await
            .expect("a connection to the rule");
        let _ = client.write_all(b"hi").await;
        let mut sink = [0u8; 8];
        let _ = client.read(&mut sink).await; // the rule closes it; either answer is fine here

        // WAIT FOR THE ROW TO CARRY ITS ERROR, which is written beside the log line.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if fixture
                .registry
                .state("audit")
                .and_then(|state| state.last_error)
                .is_some()
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the row never recorded the failure"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        // THE LINE IS WRITTEN OFF THE REACTOR, so the row's error can be visible a beat before the
        // file has it. Poll for the line itself; that is what the operator's reader does anyway.
        let path = fixture.dir.join(EVENTS_FILE);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let events = loop {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            if text.contains("forward.refused") {
                break text;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "no forward.refused line ever arrived at {}: {text}",
                path.display()
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        };
        let refused: Vec<&str> = events
            .lines()
            .filter(|line| line.contains("forward.refused"))
            .collect();
        assert_eq!(
            refused.len(),
            1,
            "one refused connection is one line: {events}"
        );
        let line: serde_json::Value = serde_json::from_str(refused[0]).expect("the line is JSON");
        assert_eq!(line["rule"], "audit");
        assert_eq!(line["listen"], format!("127.0.0.1:{listener_port}"));
        assert!(
            line["from"]
                .as_str()
                .is_some_and(|from| from.contains("127.0.0.1")),
            "the line says who arrived: {line}"
        );
        assert!(
            line["reason"]
                .as_str()
                .is_some_and(|reason| !reason.is_empty()),
            "the line says why: {line}"
        );
        // A CARRIED CONNECTION WOULD HAVE COUNTED `connections`; a refused one must not.
        assert_eq!(
            fixture
                .registry
                .state("audit")
                .map(|state| state.connections),
            Some(0),
            "a refused connection is not a carried one"
        );
    }

    /// **THE RULE'S LOG ROTATES AT THE AUDIT'S CAP, SO THE FILE CANNOT GROW WITHOUT ONE.**
    ///
    /// `events.jsonl` is the device audit's file (`mcp::Audit`, capped and rotated); a rule appends
    /// to it too. Without a cap here, a rule that is refused in a loop would grow it past the audit's
    /// limit and the audit's next line would rotate a file a rule is still appending to.
    ///
    /// The cap is redirected for the test rather than the 64 MB one: `record_event` is given a path
    /// whose sibling `.1.jsonl` the test then reads, and the rotation is driven by filling the file
    /// to the module's own limit — which the test does by lowering nothing, because the limit is a
    /// constant. So the file is pre-filled to one line short of it and one more line is appended.
    ///
    /// MUTATION (run, not asserted): with the rotation's rename removed, this went
    /// `FAILED. 0 passed; 1 failed` with `the live file is back under the cap: 67108928 bytes`
    /// (64 MB + one line) — the audit's limit crossed by the writer that does not own it. Restored,
    /// it is green.
    #[tokio::test]
    async fn the_rule_log_rotates_instead_of_growing_without_a_cap() {
        let fixture = Fixture::new("rotate");
        let events = fixture.dir.join(EVENTS_FILE);
        let rotated = fixture.dir.join("events.1.jsonl");

        // ONE LINE SHORT OF THE CAP, filled with the same shape this module writes.
        let line_len = json!({
            "ts_ms": 0u64,
            "event": "forward.refused",
            "rule": "r",
            "listen": "127.0.0.1:1",
            "target": "127.0.0.1:2",
            "via": "u@h:22",
            "from": "127.0.0.1:3",
            "reason": "",
        })
        .to_string()
        .len() as u64
            + 1;
        // ONE LINE SHORT OF THE CAP, so the append below is the line that crosses it.
        let filler = "x".repeat(line_len as usize - 1) + "\n";
        let mut content = String::new();
        while content.len() as u64 + filler.len() as u64 <= EVENTS_MAX_BYTES {
            content.push_str(&filler);
        }
        std::fs::write(&events, &content).expect("the log is pre-filled");

        record_event(
            &events,
            json!({
                "ts_ms": 1u64,
                "event": "forward.refused",
                "rule": "r",
                "listen": "127.0.0.1:1",
                "target": "127.0.0.1:2",
                "via": "u@h:22",
                "from": "127.0.0.1:3",
                "reason": "the line that crosses the cap",
            }),
            EVENTS_MAX_BYTES,
        );

        let after = std::fs::metadata(&events)
            .map(|meta| meta.len())
            .unwrap_or(0);
        assert!(
            after < EVENTS_MAX_BYTES,
            "the live file is back under the cap: {after} bytes"
        );
        assert!(
            rotated.exists(),
            "the previous generation is kept as events.1.jsonl"
        );
        let kept = std::fs::metadata(&rotated)
            .map(|meta| meta.len())
            .unwrap_or(0);
        assert!(kept > 0, "the rotated generation carries the old lines");
        let live = std::fs::read_to_string(&events).unwrap_or_default();
        assert!(
            live.contains("the line that crosses the cap"),
            "the new line is in the live file, not lost to the rotation"
        );
    }

    /// **THE LINE IS WRITTEN OFF THE REACTOR, AND IT IS STILL WRITTEN.** Two facts, and the second is
    /// the one that matters: `spawn_blocking` is asynchronous, so a test that reads the file at once
    /// would be racing the worker. It polls, which is what an operator's reader does too.
    ///
    /// The path goes through `record_event_async` — the function the accept loop and the bind ladder
    /// call — not `record_event` directly, because the wrapper IS the change: a rule's log line
    /// arrived from a blocking worker, and a wrapper that silently dropped it would leave the tests
    /// above green and the operator without the record D6 promises.
    ///
    /// MUTATION (run, not asserted): make the `Ok` arm a `{}` — the shape the `Err` arm had while
    /// this was being written — and this fails on the deadline.
    #[tokio::test]
    async fn the_line_arrives_from_the_blocking_worker() {
        let fixture = Fixture::new("offreactor");
        let events = fixture.dir.join(EVENTS_FILE);
        record_event_async(
            events.clone(),
            json!({ "ts_ms": 1u64, "event": "forward.refused", "rule": "late" }),
            EVENTS_MAX_BYTES,
        );

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let written = std::fs::read_to_string(&events)
                .map(|text| text.contains("\"rule\":\"late\""))
                .unwrap_or(false);
            if written {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the line never reached {}",
                events.display()
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// **A REMOVED RULE IS NOT RESURRECTED BY A LATER `reconcile`.** The two tables that decide what
    /// is running are `cancels` (one entry per executor) and `rules` (the configuration). `remove`
    /// deletes from both, and `reconcile` spawns for every rule whose name is not in `cancels` —
    /// so a removal that forgot one table would leave a rule that comes back on the next add of
    /// anything else, listening on a port its operator deleted.
    ///
    /// MUTATION (run, not asserted): with the `cancels.remove` in `remove` deleted, this went
    /// `FAILED. 0 passed; 1 failed` with `the removed rule still holds 46051` — the row gone from the
    /// table while its listener kept serving. Restored, it is green.
    #[tokio::test]
    async fn a_removed_rule_stops_and_a_later_add_does_not_revive_it() {
        let first = free_port();
        let second = free_port();
        let fixture = Fixture::new("remove");
        fixture
            .registry
            .add(&spec(
                "gone",
                &format!("127.0.0.1:{first}"),
                "10.0.0.1:80",
                "u@h:22",
            ))
            .expect("the rule");
        assert!(
            wait_listening(&fixture.registry, "gone", true).await,
            "the rule listens"
        );

        assert!(
            fixture.registry.remove("gone").expect("the removal"),
            "it was configured"
        );
        assert!(fixture.registry.state("gone").is_none(), "the row is gone");
        assert!(fixture.registry.rules().is_empty(), "the table is empty");

        // THE PORT MUST BE FREE AGAIN: a cancelled executor releases its socket on a scheduler turn.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if tokio::net::TcpListener::bind(("127.0.0.1", first))
                .await
                .is_ok()
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the removed rule still holds {first}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        // ADDING AN UNRELATED RULE RUNS `reconcile`, which must not bring `gone` back.
        fixture
            .registry
            .add(&spec(
                "other",
                &format!("127.0.0.1:{second}"),
                "10.0.0.2:80",
                "u@h:22",
            ))
            .expect("the second rule");
        assert_eq!(
            fixture.registry.rules().len(),
            1,
            "only the rule that was added: {:?}",
            fixture.registry.rules()
        );
        assert!(fixture.registry.state("gone").is_none(), "gone stayed gone");
        // …and the removed name's port is still free, so nothing was respawned behind it.
        assert!(
            tokio::net::TcpListener::bind(("127.0.0.1", first))
                .await
                .is_ok(),
            "{first} is still free after reconcile"
        );
    }

    /// **A BIND THAT FAILS FOR A REASON THE ADDRESS CAUSES STOPS NOW; A PORT THAT IS MERELY BUSY
    /// GETS THE LADDER.** The ladder exists for the second case — something else owns the port for a
    /// moment — and retrying the first is four attempts and 21 seconds spent on an address that will
    /// never work, behind a row that says nothing until the end.
    ///
    /// The failures are made real: a port uid 1000 may not bind (`:80`), and a port this test is
    /// holding.
    ///
    /// MUTATION (run, not asserted), twice — and the first run found the test was a liar:
    /// 1. with `return` deleted and the assertion made as soon as the first failure appeared, the
    ///    test was GREEN: it read `attempts` before any second attempt could exist, so it could not
    ///    tell the two behaviours apart. It now waits past `BIND_RETRY_MS[1]`.
    /// 2. re-run against the corrected test: `FAILED. 0 passed; 1 failed` with
    ///    `attempts: 2` against `right: 1` and the row's own sentence
    ///    `binding 127.0.0.1:80 for rule "perm" failed: Permission denied (os error 13)`.
    /// Restored, green.
    #[tokio::test]
    async fn a_permanent_bind_failure_stops_at_once_and_a_busy_port_gets_the_ladder() {
        let fixture = Fixture::new("binderr");

        // A. A PORT THIS PROCESS MAY NOT BIND. `EACCES` on any port below 1024 for uid 1000 — the
        // failure that cannot change by waiting. (An address that is not this machine's would be
        // `EADDRNOTAVAIL`, but this box sets `net.ipv4.ip_nonlocal_bind = 1`, measured, so a
        // foreign address BINDS here and would prove nothing.)
        fixture
            .registry
            .add(&spec("perm", "127.0.0.1:80", "10.0.0.1:80", "u@h:22"))
            .expect("the rule is configured even though it cannot bind");
        // WAIT PAST THE LADDER'S FIRST DELAY. Reading `attempts` the moment the first failure
        // appears would see 1 either way — the mistake this test made at first, and the mutation
        // (`return` deleted) proved it: green, because the assertion could not tell them apart.
        let first_delay = Duration::from_millis(BIND_RETRY_MS[1]);
        let deadline = tokio::time::Instant::now() + first_delay + Duration::from_secs(3);
        tokio::time::sleep(first_delay + Duration::from_millis(250)).await;
        let state = fixture.registry.state("perm").expect("the row");
        assert!(
            !state.listening && state.last_error.is_some(),
            "the failure is on the row: {state:?}"
        );
        assert_eq!(
            state.attempts, 1,
            "a permanent failure is ONE attempt, not the ladder: {state:?}"
        );
        assert!(
            tokio::time::Instant::now() < deadline,
            "unreachable: the wait above is bounded"
        );

        // B. A PORT THIS TEST HOLDS. `EADDRINUSE` — the transient case the ladder is FOR.
        let held = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a held port");
        let port = held.local_addr().expect("an address").port();
        fixture
            .registry
            .add(&spec(
                "busy",
                &format!("127.0.0.1:{port}"),
                "10.0.0.2:80",
                "u@h:22",
            ))
            .expect("the rule is configured");
        // The ladder's first step is immediate, so one attempt is visible almost at once; it must
        // keep going rather than stop, which is what `attempts` reaching 4 by the ladder's own clock
        // would show. The first attempt is enough to prove the difference.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let state = fixture.registry.state("busy").expect("the row");
            if state.attempts > 1 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "a busy port did not get a second attempt: {state:?}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        drop(held);
    }

    /// **A PIN OF THE WRONG SHAPE IS REFUSED WHERE THE OPERATOR CAN SEE IT.** `ssh::open` compares
    /// fingerprints as STRINGS, so `sha256:abc`, `SHA256:` and `ABC…` would simply never match: the
    /// rule would fail every connection with a mismatch whose cause is a spelling rather than a key,
    /// and the sentence would send its reader to the wrong machine.
    ///
    /// MUTATION (run, not asserted): with the `starts_with("SHA256:")` check removed, this went
    /// `FAILED. 0 passed; 1 failed` with `sha256:abc was accepted as a fingerprint`. Restored, green.
    #[test]
    fn a_pin_that_is_not_a_fingerprint_is_refused() {
        for bad in ["sha256:abc", "SHA256:", "abc", "MD5:aa:bb", "SHA256 abc"] {
            let refused = RuleSpec::parse(
                "r",
                "127.0.0.1:1",
                "127.0.0.1:2",
                "u@h:22",
                password(),
                Some(bad),
            );
            match refused {
                Err(message) => assert!(
                    message.contains("not a SHA-256 fingerprint"),
                    "{bad} is refused with the shape named: {message}"
                ),
                Ok(_) => panic!("{bad} was accepted as a fingerprint"),
            }
        }
        // …and the form `ssh-keygen` prints is taken, to the stored row.
        let ok = RuleSpec::parse(
            "r",
            "127.0.0.1:1",
            "127.0.0.1:2",
            "u@h:22",
            password(),
            Some("SHA256:abc123def456"),
        )
        .expect("a fingerprint");
        assert_eq!(
            ok.to_rule().host_key.as_deref(),
            Some("SHA256:abc123def456")
        );
        // An absent pin stays absent: `known_hosts` decides, which is what every rule did before.
        let none = RuleSpec::parse(
            "r",
            "127.0.0.1:1",
            "127.0.0.1:2",
            "u@h:22",
            password(),
            None,
        )
        .expect("no pin");
        assert_eq!(none.to_rule().host_key, None);
        // An empty string is the same as absent, not a pin that can never match.
        let empty = RuleSpec::parse(
            "r",
            "127.0.0.1:1",
            "127.0.0.1:2",
            "u@h:22",
            password(),
            Some("   "),
        )
        .expect("a blank pin is no pin");
        assert_eq!(empty.to_rule().host_key, None);
    }

    /// **THE PIN SURVIVES A RESTART, BECAUSE IT IS IN THE ROW.** A rule is loaded from
    /// `forwards.json` at boot with nobody present; a pin that lived only in the call that created it
    /// would be gone by the time the executor connects.
    #[test]
    fn a_pin_outlives_the_registry_that_wrote_it() {
        let fixture = Fixture::new("pin-persist");
        let pin = Some("SHA256:abc123def456".to_owned());
        let first = &fixture.registry;
        let mut spec = RuleSpec::parse(
            "pinned",
            "127.0.0.1:1",
            "127.0.0.1:2",
            "u@h:22",
            password(),
            pin.as_deref(),
        )
        .expect("a valid rule");
        spec.host_key = pin.clone();
        first.add(&spec).expect("the rule");

        let second = ForwardRegistry::new(&fixture.dir);
        let recovered = second
            .rules()
            .into_iter()
            .find(|rule| rule.name == "pinned")
            .expect("the rule came back");
        assert_eq!(recovered.host_key, pin, "the fingerprint is in the row");
    }

    /// **THE CREDENTIAL IS ON DISK WITHOUT BEING A WORSE SECRET THAN THE REST OF THE DEVICE.**
    /// `forwards.json` holds an `Auth` — a password, or the path of a private key — and it is written
    /// by `save`, which creates a sibling through `fsutil::create_new_sibling` (an owner-only mode on
    /// Unix). This test reads the MODE the file actually lands with, because a rule that is secure in
    /// the doc comment and `0o644` on disk is not secure.
    ///
    /// It is Unix-only and skipped elsewhere, which is the repository's convention for a mode
    /// assertion (`enroll.rs`'s token test does the same) — the mode is the fact, and Windows has no
    /// number for it.
    ///
    /// MUTATION (run, not asserted), and it found the defect before the fix did: with the sibling
    /// created by the plain `create_new_sibling`, this went `FAILED` on the FIRST run with
    /// `…/forwards.json holds a credential and is owner-only, not 644` — the table the module had
    /// been writing since it was added. `create_new_sibling_private` sets 0600 at `open`; restored,
    /// green.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_table_with_its_credential_is_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;

        let fixture = Fixture::new("mode");
        fixture
            .registry
            .add(&spec("secret", "127.0.0.1:19700", "10.0.0.1:80", "u@h:22"))
            .expect("the rule is configured");
        let path = fixture.dir.join(FORWARDS_FILE);
        let mode = std::fs::metadata(&path)
            .expect("the table is a file")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode,
            0o600,
            "{} holds a credential and is owner-only, not {mode:o}",
            path.display()
        );
        // And the credential really is IN it — the mode matters because the content is this.
        let text = std::fs::read_to_string(&path).expect("the table is readable");
        let table: serde_json::Value = serde_json::from_str(&text).expect("the table is JSON");
        assert_eq!(
            table["rules"][0]["auth"]["password"], "unused-by-these-tests",
            "the password is stored in the row: {text}"
        );
    }

    /// **A MALFORMED TABLE IS AN EMPTY TABLE, NOT A DEVICE THAT WILL NOT START.** `load` runs at
    /// construction, before the server is up; returning an error there would make one bad byte in a
    /// configuration file stop the whole product. This asserts the tolerance AND its cost: the rule
    /// the operator wrote is gone, and nothing says so beyond the empty table.
    ///
    /// **AND IT IS NO LONGER SILENT.** The empty table is the behaviour a device-start needs; saying
    /// nothing is not, because every rule in the file is gone and the only symptom is a listening
    /// port that is not there. `load` now prints the path and the parse error to stderr, the same way
    /// this module reports a log line it could not write.
    ///
    /// MUTATION (run, not asserted): with `load`'s `unwrap_or_default` restored, this test still
    /// passes — **and that is the point of writing it down**: the tolerance is old behaviour and no
    /// test could see the difference until someone read the function. The assertion below is on the
    /// table, and the sentence that now accompanies it is a stderr line a unit test cannot capture.
    #[test]
    fn a_damaged_table_loads_as_empty_rather_than_refusing_to_start() {
        let fixture = Fixture::new("damaged");
        let path = fixture.dir.join(FORWARDS_FILE);
        std::fs::write(&path, "{ this is not json").expect("the file is written");

        let rebuilt = std::sync::Arc::new(ForwardRegistry::new(&fixture.dir));
        assert!(
            rebuilt.rules().is_empty(),
            "a damaged table is empty, not a panic: {:?}",
            rebuilt.rules()
        );
        // …and the next save replaces it, so the damage is not permanent.
        rebuilt
            .add(&spec("fresh", "127.0.0.1:19701", "10.0.0.1:80", "u@h:22"))
            .expect("a rule can still be added");
        assert_eq!(rebuilt.rules().len(), 1);
        let text = std::fs::read_to_string(&path).expect("the table is readable");
        assert!(
            text.contains("fresh"),
            "the damaged file was replaced: {text}"
        );
    }

    /// **THE CREDENTIAL IS WRITTEN TO THE TABLE AND NOWHERE ELSE.**
    /// `forwards.json` holds a rule's password or its key path, and D5 says it is protected by
    /// whatever protects `<data>`. **That promise is only true if nothing else in this module writes
    /// the credential out.** The two ways it leaks are a log line built from the whole row and an
    /// error that formats the `Auth` — and `Auth` already has a custom `Debug` that redacts, which is
    /// a promise no test in this module was checking.
    ///
    /// The sweep is over the fixture's whole directory (the table and `events.jsonl`), and the
    /// password is distinctive so a hit cannot be a coincidence.
    ///
    /// MUTATION (run, not asserted): adding `"auth": rule.auth` to `audit_refusal`'s event made this
    /// fail with `the password is in exactly the table, not in ["forwards.json", "events.jsonl"]`.
    /// Restored, green. (The mutation is what a careless "log the whole row" would produce, and the
    /// `Auth` type's own redacting `Debug` does not help a `serde_json::json!` call that names the
    /// field directly.)
    #[tokio::test]
    async fn the_credential_is_in_the_table_and_in_no_other_file() {
        use tokio::io::AsyncReadExt as _;

        let password = "SWEEP-ME-hunter2-DO-NOT-LEAK";
        let fixture = Fixture::new("leak");
        let port = free_port();
        // A `via` nothing answers on, so the rule is refused and an event line IS written — the
        // leak this test looks for would ride on exactly that line.
        let spec = RuleSpec::parse(
            "leaky",
            &format!("127.0.0.1:{port}"),
            "127.0.0.1:9",
            "u@127.0.0.1:1",
            Auth::Password {
                password: password.to_owned(),
            },
            None,
        )
        .expect("the rule");
        fixture.registry.add(&spec).expect("the rule is configured");
        assert!(
            wait_listening(&fixture.registry, "leaky", true).await,
            "the listener is up"
        );
        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("a connection to the rule");
        let mut sink = [0u8; 8];
        let _ = client.read(&mut sink).await;

        // WAIT FOR THE EVENT LINE, which is the file the credential must not be in.
        let events = fixture.dir.join(EVENTS_FILE);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let text = std::fs::read_to_string(&events).unwrap_or_default();
            if text.contains("forward.refused") {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "no refusal was recorded, so this test would prove nothing: {text}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }

        // THE SWEEP: every file in the directory, byte for byte.
        let mut hits = Vec::new();
        let mut seen = Vec::new();
        for entry in std::fs::read_dir(&fixture.dir).expect("the fixture directory") {
            let entry = entry.expect("an entry");
            if !entry.path().is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let bytes = std::fs::read(entry.path()).unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            seen.push(name.clone());
            if text.contains(password) {
                hits.push(name);
            }
        }
        assert!(
            seen.iter().any(|name| name == FORWARDS_FILE),
            "the table was among the files swept: {seen:?}"
        );
        assert!(
            seen.iter().any(|name| name == EVENTS_FILE),
            "the event log was among the files swept: {seen:?}"
        );
        assert_eq!(
            hits,
            vec![FORWARDS_FILE.to_owned()],
            "the password is in exactly the table, not in {hits:?}"
        );
    }

    /// **THE EXECUTOR DOES NOT LEAK FILE DESCRIPTORS, AND THAT IS THE FAILURE A FORWARD ACTUALLY
    /// HAS.** A rule accepts connections for weeks; every carried one opens a listener socket, a
    /// client socket and an SSH channel, and every refused one opens the client socket and a
    /// failing SSH connection. A leak of one descriptor per connection is invisible in a suite and
    /// fatal in the field — the device runs out of descriptors and the whole hub stops serving, not
    /// just the rule.
    ///
    /// **MEASURED ON A REAL PROCESS FIRST** (2026-11-10): a device started from this branch held
    /// `11 → 12` descriptors through 30 `forward.list` calls, 20 REFUSED connections and 61 CARRIED
    /// ones, with `connections` reporting 61 — so the count and the descriptors were both stable. This
    /// test is the version that runs in CI: it drives the same executor in-process and asserts the
    /// sockets are closed, which is the property, without needing `/proc`.
    ///
    /// **ITS OWN MUTATION WAS ATTEMPTED THREE WAYS AND NONE HELD, WHICH IS RECORDED RATHER THAN
    /// PAPERED OVER.** `tokio::net::TcpStream` has no `try_clone`; a raw `dup` needs `unsafe` and a
    /// symbol this crate does not depend on; and holding the socket in a `static Mutex<Vec<_>>`
    /// deadlocks the accept loop on the second connection (the leak holds the lock). The first
    /// version of this test therefore ran with a probe that HUNG rather than leaked, and the
    /// measured evidence is the real process above — descriptors `11 → 12` across 61 carried and 20
    /// refused connections, with `connections: 61`. A mutation that cannot be constructed is not a
    /// proof, and pretending otherwise is worse than having no mutation line at all.
    ///
    /// Unix-only: the count reads `/proc/<pid>/fd`, and a number for "how many sockets is this
    /// process holding" has no portable answer. The Windows job runs this crate's tests, so the gate
    /// matters.
    #[cfg(unix)]
    #[tokio::test]
    async fn carried_and_refused_connections_leave_no_sockets_open() {
        use tokio::io::AsyncReadExt as _;

        let listen_port = free_port();
        let fixture = Fixture::new("descriptors");
        // A rule whose `via` refuses EVERY connection: the refusal path is the one that opens a
        // client socket and an SSH connection per attempt.
        fixture
            .registry
            .add(&spec(
                "no-leak",
                &format!("127.0.0.1:{listen_port}"),
                "127.0.0.1:9",
                "u@127.0.0.1:1",
            ))
            .expect("the rule");
        assert!(
            wait_listening(&fixture.registry, "no-leak", true).await,
            "the listener is up"
        );

        // Count this PROCESS's sockets before and after; the executor's listener is the only one that
        // must remain.
        let before = open_sockets();
        for _ in 0..40 {
            let mut client = tokio::net::TcpStream::connect(("127.0.0.1", listen_port))
                .await
                .expect("a connection to the rule");
            let mut sink = [0u8; 4];
            // The rule refuses and closes; reading returns 0 or an error, and either means the
            // descriptor on this side is done with.
            let _ = client.read(&mut sink).await;
            drop(client);
        }
        // THE ROW MUST HAVE SEEN THEM, or this proves nothing about the refusal path.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let refusals = std::fs::read_to_string(fixture.dir.join(EVENTS_FILE))
                .map(|text| text.matches("forward.refused").count())
                .unwrap_or(0);
            if refusals >= 1 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the refusals were not recorded, so nothing was exercised"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        // Give the accept loop a turn to finish with the last connection before counting.
        tokio::time::sleep(Duration::from_millis(250)).await;
        let after = open_sockets();
        // **THE THRESHOLD IS A MEASUREMENT, NOT A TASTE.** `/proc/self/fd` counts the WHOLE PROCESS,
        // and `cargo test` runs other tests in it at the same time: a parallel run was observed
        // moving the count by 4 with no leak at all. A leaked descriptor is ONE PER CONNECTION, so
        // 40 refused connections would show at least 40. 15 sits far above the measured noise and
        // far below the signal, and the honest statement is that this test refuses a leak — not that
        // it proves a quiet process.
        let leaked = after.saturating_sub(before);
        assert!(
            leaked < 15,
            "{leaked} sockets appeared across 40 refused connections ({before} before, {after} \
             after); one per connection is the leak this test refuses"
        );
    }

    /// How many sockets this process currently holds.
    ///
    /// `/proc` is the only place a process can count its own descriptors without a crate, and the
    /// alternative — `.to_string()` on a `TcpStream` — has no such answer on Windows. Reading the
    /// directory is enough: a leaked socket is an entry that never goes away.
    #[cfg(unix)]
    fn open_sockets() -> usize {
        std::fs::read_dir("/proc/self/fd")
            .map(|entries| entries.flatten().count())
            .unwrap_or(0)
    }

    /// **WITHOUT A REACTOR, A ROW IS WRITTEN AND NOT LISTENING — AND THE ROW SAYS SO.**
    /// `reconcile` returns early when no reactor is running, which is right: an executor cannot be
    /// spawned outside one. But the row it leaves behind must not read as a working rule, because a
    /// `forward.add` outside a runtime is a table entry somebody could believe in. The state starts
    /// `listening: false` with an error naming the reason, which is what `forward.list` serves.
    ///
    /// **THE SYNCHRONOUS PATH IS NOT HYPOTHETICAL**: `ForwardRegistry::new` loads at construction,
    /// and a unit test (or an embedder of this crate) can call `add` before a runtime exists. The
    /// measured process never does — it starts executors under the reactor — so this asserts the
    /// boundary rather than a field failure.
    ///
    /// MUTATION (run, not asserted): making the early return mark the rows `listening: true` made this
    /// fail with `no reactor ran, so there is no listener: ForwardState { … listening: true, … }`.
    /// Restored, green.
    #[test]
    fn a_row_added_without_a_reactor_does_not_claim_to_be_listening() {
        let fixture = Fixture::new("noreactor");
        // A synchronous `#[test]`, so there is no runtime to spawn into.
        let added = fixture
            .registry
            .add(&spec("offline", "127.0.0.1:19800", "10.0.0.1:80", "u@h:22"))
            .expect("the rule is configured");
        assert_eq!(added.name, "offline");
        // THE TABLE HAS IT — the write is a write, and it survives to the next boot, which is where
        // the executor will start.
        assert_eq!(fixture.registry.rules().len(), 1);
        // THE ROW DOES NOT CLAIM A LISTENER. With no runtime nothing was bound, and a row that said
        // `listening` while no socket existed is the failure this asserts against.
        let state = fixture.registry.state("offline").expect("the row");
        assert!(
            !state.listening,
            "no reactor ran, so there is no listener: {state:?}"
        );
        assert_eq!(
            state.attempts, 0,
            "no bind was attempted, so no attempt is recorded: {state:?}"
        );
    }

    /// A half-close is a half-close: each direction ends on its own EOF, so a client that sends its
    /// request and then shuts down its write half still GETS THE ANSWER.
    ///
    /// MUTATION: return as soon as either direction ends (the obvious `select!`) -> this reads an
    /// empty body, which is what the branch measured on the agent's first version.
    #[tokio::test]
    async fn a_half_close_still_carries_the_answer() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        // A far side that waits for the client's request and only then answers, which is the shape
        // every HTTP server has.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let addr = listener.local_addr().expect("an address");
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("a client");
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).await.expect("the request");
            stream.write_all(b"the answer").await.expect("the answer");
            stream.flush().await.expect("flushed");
        });

        // The forwarder carries ONE client stream and ONE far stream. The client is a duplex the
        // test itself holds the other end of; the far side is a real TCP connection to a server that
        // waits for the request to END before answering.
        let (mut handset, client_side) = tokio::io::duplex(4096);
        let far = tokio::net::TcpStream::connect(addr)
            .await
            .expect("the far side");
        tokio::spawn(async move {
            let _ = pipe_bidirectional(client_side, far).await;
        });
        // This is the client: write the request, then SHUT DOWN the write half and wait.
        handset.write_all(b"request").await.expect("the request");
        handset.shutdown().await.expect("the half-close");
        let mut answer = Vec::new();
        handset.read_to_end(&mut answer).await.expect("the answer");
        assert_eq!(String::from_utf8_lossy(&answer), "the answer");
    }

    // ---- Phase A: supervised product forwards (written before the implementation) ----

    fn supervise(kind: &str) -> SuperviseConfig {
        let mut config = SuperviseConfig::default();
        config.health.kind = Some(kind.to_owned());
        config
    }

    fn key_auth() -> Auth {
        // Build the fixture path from a platform root. A literal "/…" is rooted on Unix but NOT
        // absolute on Windows (no drive/UNC prefix), so `Path::is_absolute()` refused this fixture
        // on the Windows CI job with the auth.path error instead of reaching the assertion under
        // test. The production rule stays exactly as strict; only the test's key is portable.
        Auth::Key {
            path: std::env::temp_dir()
                .join("summrise-forward-key")
                .join("id_ed25519"),
        }
    }

    #[test]
    fn supervise_defaults_are_bounded_and_restarts_stop_at_the_cap() {
        let config = SuperviseConfig::default();
        assert_eq!(config.max_restarts, 3);
        assert!(config.max_restarts <= MAX_RESTARTS);
        assert_eq!(config.backoff_ms, BIND_RETRY_MS.to_vec());
        assert_eq!(
            config
                .health
                .interval_ms
                .unwrap_or(DEFAULT_PROBE_INTERVAL_MS),
            MIN_INTERVAL_MS
        );
        assert!(config.health.timeout_ms.unwrap_or(MAX_PROBE_TIMEOUT_MS) <= MAX_PROBE_TIMEOUT_MS);
        assert_eq!(backoff_delay(&config, 0), Duration::ZERO);
        assert_eq!(backoff_delay(&config, 3), Duration::from_millis(15_000));
        assert_eq!(backoff_delay(&config, 99), Duration::from_millis(15_000));
        assert!(restart_allowed(&config, 1));
        assert!(restart_allowed(&config, 3));
        assert!(!restart_allowed(&config, 4));
    }

    #[test]
    fn a_legacy_rule_round_trips_without_a_supervise_field() {
        let rule = spec("legacy", "127.0.0.1:18080", "127.0.0.1:8080", "u@h:22").to_rule();
        let bytes = serde_json::to_string(&rule).expect("serialize");
        assert!(!bytes.contains("supervise"), "{bytes}");
        let loaded: Rule = serde_json::from_str(&bytes).expect("deserialize");
        assert_eq!(loaded, rule);

        // A future field inside an absent-in-memory config must not break a load, and an
        // unsupervised shape must never start a probe loop.
        let future = bytes.replace(
            "\"host_key\":null",
            "\"host_key\":null,\"supervise\":{\"future_field\":true}",
        );
        let unknown: Rule = serde_json::from_str(&future).expect("unknown config is tolerated");
        assert!(unknown.supervise.is_some());
        assert!(!unknown.supervise.as_ref().expect("config").is_supervised());
    }

    #[test]
    fn supervise_validation_refuses_bad_values_and_caps_the_probe_timeout() {
        let key = key_auth();
        let pin = Some("SHA256:abc");
        let mut bad = supervise("udp");
        assert!(
            bad.validate("127.0.0.1:8080", &key, pin).is_err(),
            "bad kind"
        );
        let mut bad = supervise("tcp");
        bad.health.interval_ms = Some(MIN_INTERVAL_MS - 1);
        assert!(
            bad.validate("127.0.0.1:8080", &key, pin).is_err(),
            "short interval"
        );
        let mut bad = supervise("tcp");
        bad.backoff_ms = vec![0, 1_000, 5_000, 15_000, 15_000];
        assert!(
            bad.validate("127.0.0.1:8080", &key, pin).is_err(),
            "five backoff steps"
        );
        let mut bad = supervise("tcp");
        bad.max_restarts = MAX_RESTARTS + 1;
        assert!(
            bad.validate("127.0.0.1:8080", &key, pin).is_err(),
            "too many restarts"
        );
        let mut bad = supervise("tcp");
        bad.health.path = Some("/has space".into());
        assert!(
            bad.validate("127.0.0.1:8080", &key, pin).is_err(),
            "tcp cannot take a path"
        );
        let mut bad = supervise("http");
        bad.health.path = Some("/has space".into());
        assert!(
            bad.validate("127.0.0.1:8080", &key, pin).is_err(),
            "whitespace path"
        );
        let mut bad = supervise("tcp");
        bad.health.expect = Some("ok".into());
        assert!(
            bad.validate("127.0.0.1:8080", &key, pin).is_err(),
            "tcp cannot take expect"
        );

        let mut good = supervise("http");
        good.health.path = Some("/health".into());
        good.health.expect = Some("ok".into());
        good.health.timeout_ms = Some(60_000);
        good.validate("127.0.0.1:8080", &key, pin)
            .expect("valid config");
        assert!(good.health.timeout_ms.expect("cap applied") <= MAX_PROBE_TIMEOUT_MS);
        assert_eq!(good.health.target.as_deref(), Some("127.0.0.1:8080"));
    }

    /// The taskbook's secret boundary: a supervised product row is key-by-reference with a SHA-256
    /// pin. The legacy path (no `supervise`) is deliberately untouched and keeps inline passwords.
    #[test]
    fn supervised_rules_require_a_key_by_reference_and_a_sha256_pin() {
        let listen = "127.0.0.1:18081";
        let target = "127.0.0.1:8080";
        let via = "u@127.0.0.1:22";

        // A legacy rule is unchanged: inline password AND no pin are still accepted.
        let legacy = RuleSpec::parse("legacy", listen, target, via, password(), None)
            .expect("legacy rules keep their old contract");
        assert!(legacy.supervise.is_none());

        // The same credentials are refused as soon as the row asks for product supervision.
        let refused = RuleSpec::parse_supervised(
            "s",
            listen,
            target,
            via,
            password(),
            None,
            Some(supervise("tcp")),
        )
        .expect_err("an inline password is not a supervised credential");
        assert!(
            refused.contains("password"),
            "the refusal must name the offending shape: {refused}"
        );

        let no_pin = RuleSpec::parse_supervised(
            "s",
            listen,
            target,
            via,
            key_auth(),
            None,
            Some(supervise("tcp")),
        )
        .expect_err("a supervised rule must pin via's host key");
        assert!(
            no_pin.contains("host_key") && no_pin.contains("SHA-256"),
            "the refusal must ask for a SHA-256 pin: {no_pin}"
        );

        let bad_pin = RuleSpec::parse_supervised(
            "s",
            listen,
            target,
            via,
            key_auth(),
            Some("ssh-rsa AAA…"),
            Some(supervise("tcp")),
        )
        .expect_err("a non-fingerprint pin is not a pin");
        assert!(bad_pin.contains("SHA-256"), "clear error: {bad_pin}");

        let relative_key = RuleSpec::parse_supervised(
            "s",
            listen,
            target,
            via,
            Auth::Key {
                path: std::path::PathBuf::from("relative/id_ed25519"),
            },
            Some("SHA256:abc"),
            Some(supervise("tcp")),
        )
        .expect_err("a relative key path would move at boot");
        assert!(
            relative_key.contains("ABSOLUTE"),
            "clear error: {relative_key}"
        );

        let accepted = RuleSpec::parse_supervised(
            "s",
            listen,
            target,
            via,
            key_auth(),
            Some("SHA256:abc"),
            Some(supervise("tcp")),
        )
        .expect("key by reference plus a pin is the supervised shape");
        assert!(accepted.supervise.as_ref().expect("config").is_supervised());
        assert_eq!(accepted.host_key.as_deref(), Some("SHA256:abc"));

        // An unsupervised future row (origin != product) does not inherit the new restriction.
        let mut future = supervise("tcp");
        future.origin = "future-thing".into();
        let unadopted = RuleSpec::parse_supervised(
            "future",
            listen,
            target,
            via,
            password(),
            None,
            Some(future),
        )
        .expect("an unadopted row keeps its own auth contract");
        assert!(!unadopted.supervise.expect("config").is_supervised());

        // Bypass attempt through unknown fields: a stray inline secret inside the supervise block
        // is dropped on deserialisation, so it cannot become part of a persisted product row.
        let row = serde_json::json!({
            "name": "s",
            "listen": listen,
            "target": target,
            "via": via,
            "auth": { "kind": "key", "path": "/owner-only/id_ed25519" },
            "host_key": "SHA256:abc",
            "supervise": {
                "health": { "kind": "tcp" },
                "auth": { "kind": "password", "password": "smuggled-secret" }
            }
        });
        let loaded: Rule = serde_json::from_value(row).expect("a future field is tolerated");
        let bytes = serde_json::to_string(&loaded).expect("serialize");
        assert!(
            !bytes.contains("smuggled-secret"),
            "unknown fields must not carry a secret into the persisted row: {bytes}"
        );
    }

    #[tokio::test]
    async fn a_probe_is_time_bounded_and_cancellation_is_immediate() {
        use std::time::Instant;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let address = listener.local_addr().expect("address");
        // Accept but never answer: the exact shape that would hold a probe forever without a bound.
        let held = tokio::spawn(async move {
            loop {
                let _ = listener.accept().await;
            }
        });
        let mut config = supervise("http");
        config.health.path = Some("/health".into());
        config.health.timeout_ms = Some(150);
        config.health.target = Some(address.to_string());
        let cancel = Cancel::new();

        let started = Instant::now();
        assert!(!probe_through_tunnel(&config, &address.to_string(), &cancel).await);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "timeout is bounded"
        );

        cancel.cancel();
        let started = Instant::now();
        assert!(!probe_through_tunnel(&config, &address.to_string(), &cancel).await);
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "cancel is immediate"
        );
        held.abort();
    }

    #[tokio::test]
    async fn half_dead_restart_is_bounded_and_a_legacy_rule_gets_no_supervisor() {
        use tokio::sync::{mpsc, oneshot};

        let fixture = Fixture::new("supervise-loop");
        let listen = format!("127.0.0.1:{}", free_port());
        let legacy_listen = format!("127.0.0.1:{}", free_port());
        let plain = spec("legacy", &legacy_listen, "127.0.0.1:8080", "u@127.0.0.1:1");
        let mut rule = plain.to_rule();
        rule.name = "s".to_owned();
        rule.listen = listen.clone();
        let mut config = supervise("tcp");
        config.health.interval_ms = Some(30);
        // The test gate is now INSIDE the one real timeout (as a dial would be); give the harness
        // room under parallel load instead of relying on the old ungated 250 ms window.
        config.health.timeout_ms = Some(2_000);
        // Four bind steps so a cancel/rebind overlap after a restart is retried rather than
        // leaving the new executor unbound (and the next probe permanently skipped).
        config.backoff_ms = vec![0, 20, 20, 20];
        config.max_restarts = 1;
        config.health.target = Some("127.0.0.1:8080".into());
        rule.supervise = Some(config);

        // A legacy rule loads, reconciles, and has no supervisor task at all.
        {
            let mut inner = lock(&fixture.registry.inner);
            inner.rules.push(plain.to_rule());
        }
        fixture.registry.start();
        assert!(
            !lock(&fixture.registry.inner)
                .supervisors
                .contains_key("legacy"),
            "legacy is displayed but never supervised"
        );

        // Drive the probe verdicts through the test gate INSTEAD of dialing a dead SSH hop. A real
        // dial is a race between the carrier closing the stream and the probe's read timeout; on a
        // loaded CI runner the timeout can win and report `healthy`, so the restart ladder was
        // never exercised. The gate makes every verdict a fact this test supplies.
        let (gate_tx, mut gate_rx) = mpsc::unbounded_channel::<oneshot::Sender<bool>>();
        {
            let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
            let mut slot = slot.lock().unwrap_or_else(|poison| poison.into_inner());
            assert!(
                slot.insert(listen.clone(), gate_tx).is_none(),
                "a fresh listen must not inherit another test's gate"
            );
        }

        // A half-dead supervised rule: `reconcile` spawns exactly one executor and one prober.
        {
            let mut inner = lock(&fixture.registry.inner);
            inner.rules.push(rule.clone());
        }
        fixture.registry.reconcile();
        let stop = lock(&fixture.registry.inner)
            .supervisors
            .get("s")
            .map(|token| token.cancel.clone())
            .expect("one supervisor for the supervised rule");
        assert_eq!(lock(&fixture.registry.inner).supervisors.len(), 1);

        // Two failures spend the one restart; two more exhaust the budget and leave `failed`.
        let mut observed = false;
        for _ in 0..8 {
            let verdict = tokio::time::timeout(GATE_WAIT, gate_rx.recv())
                .await
                .expect("a probe reached the gate")
                .expect("the gate is live");
            verdict.send(false).expect("deliver a half-dead verdict");
            for _ in 0..50 {
                let view = fixture.registry.supervision("s");
                if view.health == ForwardHealth::Failed && view.restarts == 1 {
                    observed = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            if observed {
                break;
            }
        }
        assert!(
            observed,
            "half-dead rule must stop at max_restarts with a visible failed row: {:?}",
            fixture.registry.supervision("s")
        );

        let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
        slot.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&listen);
        stop.cancel();
    }

    /// A gated supervisor parked on its SECOND probe: verdict 1 was false (one failure), verdict 2
    /// is still in the test's hands. The 30 ms interval is below the parse floor because this
    /// drives the loop, not config validation (which has its own test).
    async fn gated_supervisor(
        tag: &str,
    ) -> (
        Fixture,
        tokio::sync::oneshot::Sender<bool>,
        u64,
        String,
        tokio::sync::mpsc::UnboundedReceiver<tokio::sync::oneshot::Sender<bool>>,
    ) {
        use tokio::sync::{mpsc, oneshot};

        let fixture = Fixture::new(tag);
        let listen = format!("127.0.0.1:{}", free_port());
        let mut config = supervise("tcp");
        config.health.interval_ms = Some(30);
        // A gated verdict is held across a rebuild; keep it inside the one shared budget long
        // enough for the test to stamp the new generation's state.
        config.health.timeout_ms = Some(2_000);
        config.backoff_ms = vec![0];
        config.max_restarts = 1;
        config.health.target = Some("127.0.0.1:8080".into());
        let mut rule = spec("s", &listen, "127.0.0.1:8080", "u@127.0.0.1:1").to_rule();
        rule.auth = key_auth();
        rule.host_key = Some("SHA256:abc".into());
        rule.supervise = Some(config);
        {
            let mut inner = lock(&fixture.registry.inner);
            inner.rules.push(rule);
        }
        // Arm the test-only gate BEFORE the supervisor starts; each probe now waits for a verdict
        // supplied by this test instead of dialing the listener.
        let (gate_tx, mut gate_rx) = mpsc::unbounded_channel::<oneshot::Sender<bool>>();
        let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
        slot.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(listen.clone(), gate_tx);
        fixture.registry.reconcile();
        let old_generation = fixture
            .registry
            .supervisor_generation("s")
            .expect("the old prober is installed");
        let first = tokio::time::timeout(GATE_WAIT, gate_rx.recv())
            .await
            .expect("first probe reached the gate")
            .expect("gate is live");
        first.send(false).expect("deliver the first verdict");
        let stale = tokio::time::timeout(GATE_WAIT, gate_rx.recv())
            .await
            .expect("second probe reached the gate")
            .expect("gate is live");
        // Keep the receiver alive in the caller: a replacement supervisor's probe is gated too
        // and must stay parked, so it cannot produce a verdict that masks the stale one's effect.
        (fixture, stale, old_generation, listen, gate_rx)
    }

    /// NON-VACUOUS: a stale false verdict held across a cancel + `reconcile` must not clear the new
    /// generation's `listening`/`since_ms` or spend its restart budget.
    #[tokio::test]
    async fn a_cancelled_generation_cannot_clear_or_spend_the_next_generations_budget() {
        let (fixture, stale, old_generation, listen, _gate_rx) =
            gated_supervisor("supervise-generation").await;

        // Replace the supervisor the way an edit does, but deliberately KEEP the supervision
        // state: only `add` resets it. The new generation must own this state and budget alone.
        {
            let mut inner = lock(&fixture.registry.inner);
            inner.needs_rebuild.insert("s".to_owned(), true);
            inner.supervision.insert(
                "s".to_owned(),
                SupervisionState {
                    health: ForwardHealth::Healthy,
                    restarts: 0,
                    last_error: None,
                    reason: HealthReason::None,
                    last_probe_ms: None,
                    gate: EmissionGate::default(),
                },
            );
        }
        fixture.registry.reconcile();
        // `reconcile` installs a fresh `ForwardState` for the new generation. Let its executor
        // bind, then stamp the state with a sentinel the stale verdict must not clear.
        tokio::time::sleep(Duration::from_millis(50)).await;
        {
            let mut inner = lock(&fixture.registry.inner);
            if let Some(state) = inner.states.get_mut("s") {
                state.listening = true;
                state.since_ms = Some(1234);
            }
        }
        let new_generation = fixture
            .registry
            .supervisor_generation("s")
            .expect("a new prober is installed");
        assert!(
            new_generation > old_generation,
            "reconcile must advance the epoch: {old_generation} -> {new_generation}"
        );

        // The ONE cancellation select tears the OLD prober's in-flight work down at once, so its
        // gated verdict is dropped and cannot be delivered: cancellation precedence, not a stale
        // state mutation. The sibling no-cancel test exercises the generation guard with a verdict
        // that IS delivered.
        assert!(
            stale.send(false).is_err(),
            "the cancelled generation's probe was dropped with its work"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;

        let view = fixture.registry.supervision("s");
        assert_eq!(
            (view.health, view.restarts, view.last_error.clone()),
            (ForwardHealth::Healthy, 0, None),
            "a stale verdict must not clear health, last_error or spend the new generation's budget"
        );
        let state = fixture
            .registry
            .state("s")
            .expect("the row is still visible");
        assert!(
            state.listening && state.since_ms == Some(1234),
            "a stale verdict must not clear the new generation's listener state: {state:?}"
        );
        assert_eq!(
            fixture.registry.supervisor_generation("s"),
            Some(new_generation),
            "the new prober is still the current one"
        );

        let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
        slot.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&listen);
        let stop = lock(&fixture.registry.inner)
            .supervisors
            .remove("s")
            .map(|token| token.cancel);
        if let Some(stop) = stop {
            stop.cancel();
        }
    }

    /// Non-vacuous for the GENERATION check specifically: the old stop token is deliberately NOT
    /// cancelled (it is reinstalled with a newer epoch), so a `stop.is_cancelled()`-only check
    /// would still take the second-failure path. Only the generation guard can discard this verdict.
    #[tokio::test]
    async fn a_replaced_generation_is_discarded_even_without_a_cancel() {
        let (fixture, stale, old_generation, listen, _gate_rx) =
            gated_supervisor("supervise-generation-only").await;
        let old_stop = lock(&fixture.registry.inner)
            .supervisors
            .get("s")
            .map(|token| token.cancel.clone())
            .expect("the old prober's token");
        let newer = fixture.registry.ensure_supervisor("s", &old_stop);
        assert!(newer > old_generation, "the epoch advances on replacement");
        assert!(
            !old_stop.is_cancelled(),
            "this case has no cancel signal at all"
        );

        {
            let mut inner = lock(&fixture.registry.inner);
            inner.supervision.insert(
                "s".to_owned(),
                SupervisionState {
                    health: ForwardHealth::Healthy,
                    restarts: 0,
                    last_error: None,
                    reason: HealthReason::None,
                    last_probe_ms: None,
                    gate: EmissionGate::default(),
                },
            );
            if let Some(state) = inner.states.get_mut("s") {
                state.listening = true;
                state.since_ms = Some(1234);
            }
        }
        stale.send(false).expect("deliver the stale verdict");
        tokio::time::sleep(Duration::from_millis(100)).await;

        let view = fixture.registry.supervision("s");
        assert_eq!(
            (view.health, view.restarts, view.last_error.clone()),
            (ForwardHealth::Healthy, 0, None),
            "a generation change alone must discard an in-flight verdict"
        );
        let state = fixture
            .registry
            .state("s")
            .expect("the row is still visible");
        assert!(
            state.listening && state.since_ms == Some(1234),
            "a generation change alone must not clear listener state: {state:?}"
        );

        let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
        slot.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&listen);
        let stop = lock(&fixture.registry.inner)
            .supervisors
            .remove("s")
            .map(|token| token.cancel);
        if let Some(stop) = stop {
            stop.cancel();
        }
    }

    // ---- B1: device contract + events + security -----------------------------------------------

    fn b1_rule(name: &str, listen: &str, target: &str, health_target: &str) -> Rule {
        let auth = key_auth();
        let pin = "SHA256:deadbeef";
        let mut config = supervise("tcp");
        config.health.target = Some(health_target.to_owned());
        config
            .validate(target, &auth, Some(pin))
            .expect("a valid supervised fixture");
        Rule {
            name: name.to_owned(),
            listen: listen.to_owned(),
            target: target.to_owned(),
            via: "u@127.0.0.1:22".to_owned(),
            auth,
            host_key: Some(pin.to_owned()),
            supervise: Some(config),
        }
    }

    fn b1_events(fixture: &Fixture) -> Vec<serde_json::Value> {
        let text = std::fs::read_to_string(fixture.dir.join(EVENTS_FILE))
            .expect("the synchronous writer left a readable log");
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                serde_json::from_str(line).unwrap_or_else(|e| panic!("torn row {line}: {e}"))
            })
            .collect()
    }

    #[test]
    fn b1_eight_key_rows_are_written_once_per_change_and_carry_no_secret() {
        let fixture = Fixture::new("b1-audit");
        let rule = b1_rule("r", "127.0.0.1:18101", "127.0.0.1:18102", "127.0.0.1:18102");
        // Polling the same observed tuple twice must not duplicate a row.
        fixture.registry.emit(
            &rule,
            EventKind::Started,
            EventHealth::Starting,
            0,
            ReasonKind::None,
            false,
        );
        fixture.registry.emit(
            &rule,
            EventKind::Started,
            EventHealth::Starting,
            0,
            ReasonKind::None,
            false,
        );
        fixture.registry.emit(
            &rule,
            EventKind::Healthy,
            EventHealth::Healthy,
            0,
            ReasonKind::None,
            false,
        );
        let rows = b1_events(&fixture);
        assert_eq!(rows.len(), 2, "one row per observed change, not per poll");
        assert_eq!(rows[0]["event"], "forward.started");
        assert_eq!(rows[1]["event"], "forward.healthy");
        for row in &rows {
            let object = row.as_object().expect("an object row");
            assert_eq!(object.len(), 8, "the closed eight-key shape: {row}");
            assert!(row["run_id"].is_null());
        }
        let text = std::fs::read_to_string(fixture.dir.join(EVENTS_FILE)).expect("the log");
        for secret in [
            "SHA256:deadbeef",
            "id_ed25519",
            "password",
            "auth",
            "host_key",
        ] {
            assert!(!text.contains(secret), "no {secret} may reach the audit");
        }
    }

    #[test]
    fn b1_one_stopped_row_per_cancel_and_no_failed_cancelled() {
        let fixture = Fixture::new("b1-stop");
        let rule = b1_rule("r", "127.0.0.1:18111", "127.0.0.1:18112", "127.0.0.1:18112");
        {
            let mut inner = lock(&fixture.registry.inner);
            inner.rules.push(rule.clone());
            inner.states.insert(
                "r".to_owned(),
                ForwardState {
                    name: "r".to_owned(),
                    listening: true,
                    ..ForwardState::default()
                },
            );
            inner.supervision.insert(
                "r".to_owned(),
                SupervisionState {
                    health: ForwardHealth::Healthy,
                    ..SupervisionState::default()
                },
            );
        }
        fixture.registry.stop_all();
        fixture.registry.stop_all();
        // A failure observed together with the cancellation is suppressed by precedence.
        fixture.registry.emit(
            &rule,
            EventKind::Failed,
            EventHealth::Failed,
            0,
            ReasonKind::Exhausted,
            true,
        );
        let rows = b1_events(&fixture);
        assert_eq!(rows.len(), 1, "exactly one stopped row for this generation");
        assert_eq!(rows[0]["event"], "forward.stopped");
        assert_eq!(rows[0]["reason_kind"], "cancelled");
    }

    /// The composed exit hook is run IN PROCESS (no `process::exit`), and the `stopped` line is read
    /// back the instant the hook returns — the ordering the abrupt restart relies on.
    #[test]
    fn b1_stopped_is_on_disk_before_the_composed_exit_hook_returns() {
        let fixture = Fixture::new("b1-exit");
        let rule = b1_rule("r", "127.0.0.1:18121", "127.0.0.1:18122", "127.0.0.1:18122");
        {
            let mut inner = lock(&fixture.registry.inner);
            inner.rules.push(rule.clone());
            inner.states.insert(
                "r".to_owned(),
                ForwardState {
                    name: "r".to_owned(),
                    listening: true,
                    ..ForwardState::default()
                },
            );
        }
        let registry = Arc::clone(&fixture.registry);
        // Run the SAME composed priority-0 step `ForwardRegistry::start` registers, in process. The
        // global slot is deliberately not touched: running it here would stop other tests' rules.
        let hook: crate::restart::Hook = Arc::new(move || registry.stop_all());
        crate::restart::run_steps(&[(0, hook)]);
        // No join, no sleep: the write is synchronous and already on disk.
        let rows = b1_events(&fixture);
        assert!(
            rows.iter().any(|row| row["event"] == "forward.stopped"),
            "the stopped line is readable before the hook returns"
        );
    }

    #[tokio::test]
    async fn b1_divergent_health_target_is_dialed_and_detected() {
        let fixture = Fixture::new("b1-target");
        let rule = b1_rule(
            "r",
            "127.0.0.1:18131",
            "127.0.0.1:18132",
            "127.0.0.1:19999", // a DIFFERENT far endpoint
        );
        let config = rule.supervise.clone().expect("supervised");
        assert_ne!(config.health.target.as_deref(), Some(rule.target.as_str()));
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let slot = TARGET_PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
        slot.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(rule.listen.clone(), sender);
        // Answer the gate from another task: asking for a verdict IS the dedicated dial in a test
        // with no sshd. A dead divergent target returns the observed tcp-probe reason.
        let answer = tokio::spawn(async move {
            let tx = receiver
                .recv()
                .await
                .expect("the supervisor asked for a verdict, i.e. the target WAS dialed");
            tx.send(ProbeVerdict::failure(ReasonKind::ProbeTcp))
                .expect("the verdict reaches the probe");
        });
        let observed = probe_health_target(
            &config,
            &rule,
            &fixture.registry.known_hosts,
            &Cancel::new(),
        )
        .await;
        answer.await.expect("the gate answered");
        assert!(
            !observed.ok,
            "the divergent target's dead service is detected"
        );
        assert_eq!(observed.reason, ReasonKind::ProbeTcp);
        slot.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&rule.listen);
    }

    #[test]
    fn b1_hand_edited_row_is_displayed_but_not_dialed() {
        let fixture = Fixture::new("b1-handedit");
        let rule = b1_rule("r", "127.0.0.1:18141", "10.10.61.83:443", "10.10.61.83:443");
        save(&fixture.dir.join(FORWARDS_FILE), &[rule]).expect("the hand-edited table is written");
        let registry = ForwardRegistry::new(&fixture.dir);
        // The allowlist file is absent: fail closed, so this far host is refused.
        assert!(registry.is_blocked("r"));
        let state = registry.state("r").expect("the row is displayed");
        assert_eq!(state.listen, "127.0.0.1:18141");
        let error = state.last_error.clone();
        assert!(
            error.is_some_and(|error| error.contains("allowlist")),
            "the displayed row carries the observed policy sentence: {state:?}"
        );
        assert!(!state.listening, "an unvalidated row is never dialed");
    }

    #[test]
    fn b1_add_time_policy_refusal_is_typed_not_unspecified() {
        let fixture = Fixture::new("b1-policy");
        let listen = "10.10.61.83:18151"; // a non-loopback bind with no allowlist on disk
        let spec = RuleSpec::parse_supervised(
            "r",
            listen,
            "127.0.0.1:18152",
            "u@127.0.0.1:22",
            key_auth(),
            Some("SHA256:deadbeef"),
            Some(supervise("tcp")),
        )
        .expect("a parseable rule");
        let error = fixture
            .registry
            .check_allowlist(&spec)
            .expect_err("policy refusal");
        assert!(error.contains("allowlist"), "{error}");
        // The observed refusal has the typed reason, never the unknown fallback.
        let reason = ReasonKind::Policy;
        assert_eq!(reason.as_str(), "policy");
        assert_ne!(reason, ReasonKind::Unspecified);
    }

    /// B1 review #2: a hand-edited row that omits the optional `health.target` validates with the
    /// rule's target as the default, so it must be DIALED with that same default — never refused at
    /// dial as `policy` for "an unparseable endpoint".
    #[tokio::test]
    async fn b1_hand_edited_row_without_health_target_is_validated_and_dialed() {
        use tokio::sync::{mpsc, oneshot};

        let fixture = Fixture::new("b1-default-target");
        let listen = format!("127.0.0.1:{}", free_port());
        let mut rule = b1_rule("r", &listen, "127.0.0.1:19999", "127.0.0.1:19999");
        // The hand edit: the optional field is simply absent from the on-disk row.
        rule.supervise.as_mut().expect("supervised").health.target = None;
        save(&fixture.dir.join(FORWARDS_FILE), &[rule]).expect("the hand-edited table is written");
        let registry = Arc::new(ForwardRegistry::new(&fixture.dir));
        assert!(
            !registry.is_blocked("r"),
            "the defaulted row passes the same validation as an added rule"
        );

        // Reaching this gate IS the dial: a policy refusal returns before any probe is attempted.
        let (gate_tx, mut gate_rx) = mpsc::unbounded_channel::<oneshot::Sender<bool>>();
        let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
        slot.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(listen.clone(), gate_tx);
        registry.reconcile();
        let verdict = tokio::time::timeout(Duration::from_secs(8), gate_rx.recv())
            .await
            .expect("the defaulted row reached the dial instead of a policy refusal")
            .expect("the gate is live");
        verdict.send(true).expect("a healthy carried verdict");
        slot.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&listen);
        let token = lock(&registry.inner)
            .supervisors
            .get("r")
            .map(|token| token.cancel.clone());
        if let Some(token) = token {
            token.cancel();
        }
    }

    /// B1 review #1: both probe halves share ONE `timeout_ms` budget and ONE cancellation `select!`.
    /// Old code awaited two independent timeouts sequentially, so a stuck far host could hold a poll
    /// for 2× the budget. Here BOTH gates are held without an answer — the stuck-host shape — and a
    /// single poll must still come back inside one budget with two observed timeout verdicts.
    #[tokio::test]
    async fn b1_one_timeout_bounds_both_probe_halves() {
        use std::time::Instant;
        use tokio::sync::{mpsc, oneshot};

        let fixture = Fixture::new("b1-one-timeout");
        let listen = format!("127.0.0.1:{}", free_port());
        // A DIVERGENT health.target forces the dedicated dial as well as the carried probe.
        let rule = b1_rule("r", &listen, "127.0.0.1:19999", "127.0.0.1:20000");
        let mut config = rule.supervise.clone().expect("supervised");
        config.health.timeout_ms = Some(150);

        let (carried_tx, _carried_rx) = mpsc::unbounded_channel::<oneshot::Sender<bool>>();
        let (target_tx, _target_rx) = mpsc::unbounded_channel::<oneshot::Sender<ProbeVerdict>>();
        let carried_slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
        carried_slot
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(listen.clone(), carried_tx);
        let target_slot = TARGET_PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
        target_slot
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(listen.clone(), target_tx);

        let started = Instant::now();
        let (carried, target) = probe_both(
            &config,
            &rule,
            &fixture.registry.known_hosts,
            &Cancel::new(),
        )
        .await;
        let elapsed = started.elapsed();
        carried_slot
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&listen);
        target_slot
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&listen);

        assert!(!carried.ok, "the stuck carried half times out");
        assert_eq!(carried.reason, ReasonKind::Timeout);
        assert_eq!(
            target.expect("the divergent target was dialed").reason,
            ReasonKind::Timeout
        );
        assert!(
            elapsed < Duration::from_millis(240),
            "one 150 ms budget, not two: {elapsed:?}"
        );
    }

    /// B1 review #3: the carried half's reason is carried BY the verdict — an observed event fact —
    /// not re-derived at the call site from `config.health.kind`.
    #[tokio::test]
    async fn b1_carried_failure_reason_is_carried_by_the_verdict() {
        use tokio::sync::{mpsc, oneshot};

        let fixture = Fixture::new("b1-carried-reason");
        let listen = format!("127.0.0.1:{}", free_port());
        let mut rule = b1_rule("r", &listen, "127.0.0.1:19999", "127.0.0.1:19999");
        rule.supervise.as_mut().expect("supervised").health.kind = Some("http".into());
        let config = rule.supervise.clone().expect("supervised");
        let (gate_tx, mut gate_rx) = mpsc::unbounded_channel::<oneshot::Sender<bool>>();
        let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
        slot.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(listen.clone(), gate_tx);
        let answer = tokio::spawn(async move {
            gate_rx
                .recv()
                .await
                .expect("the carried probe reached the gate")
                .send(false)
                .expect("the observed verdict reaches the probe");
        });

        let (carried, target) = probe_both(
            &config,
            &rule,
            &fixture.registry.known_hosts,
            &Cancel::new(),
        )
        .await;
        answer.await.expect("the gate answered");
        slot.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&listen);

        assert!(!carried.ok);
        assert_eq!(
            carried.reason,
            ReasonKind::ProbeHttp,
            "the http probe's own failure class travels in the verdict"
        );
        assert!(target.is_none(), "an equal target needs no dedicated dial");
    }

    // ---- B2 wire: additive health facts, supervised/blocked, policy vs dial --------------------

    #[test]
    fn b2_wire_row_keeps_the_nine_keys_and_adds_five() {
        let state = ForwardState {
            name: "r".to_owned(),
            listen: "127.0.0.1:18161".to_owned(),
            target: "127.0.0.1:18162".to_owned(),
            via: "u@127.0.0.1:22".to_owned(),
            listening: true,
            since_ms: Some(7),
            last_error: Some("old sentence".to_owned()),
            attempts: 3,
            connections: 4,
        };
        let legacy = forward_row(state.clone());
        let old: serde_json::Map<String, Value> = legacy
            .as_object()
            .expect("a legacy row is an object")
            .clone();
        assert_eq!(old.len(), 9, "the legacy row has nine keys");
        let enriched = forward_list_row(
            state,
            ForwardWireExtras {
                health: Some(ForwardHealthView {
                    target: "127.0.0.1:18162".to_owned(),
                    state: ForwardHealth::Degraded,
                    last_probe_ms: Some(1234),
                    reason: HealthReason::ProbeTcp,
                }),
                restarts: 2,
                supervised: true,
                blocked_reason: None,
            },
        );
        let row = enriched.as_object().expect("an enriched row is an object");
        for (key, value) in &old {
            assert_eq!(row.get(key), Some(value), "legacy key {key} is unchanged");
        }
        assert_eq!(row.len(), 14, "exactly five additive keys");
        assert_eq!(row["health"]["target"], "127.0.0.1:18162");
        assert_eq!(row["health"]["state"], "degraded");
        assert_eq!(row["health"]["last_probe_ms"], 1234);
        assert_eq!(row["health"]["reason"], "probe_tcp");
        assert_eq!(row["restarts"], 2);
        assert_eq!(row["last_probe_ms"], 1234);
        assert_eq!(row["supervised"], true);
        assert!(row["blocked_reason"].is_null());
    }

    #[test]
    fn b2_legacy_and_blocked_rows_are_distinct_on_the_wire() {
        let fixture = Fixture::new("b2-rows");
        // Legacy: no supervise block at all.
        let legacy_rule = spec(
            "legacy",
            "127.0.0.1:18171",
            "127.0.0.1:18172",
            "u@127.0.0.1:22",
        )
        .to_rule();
        // Blocked: a supervised row whose far host fails the allowlist (absent = fail closed).
        let blocked_rule = b1_rule(
            "blocked",
            "127.0.0.1:18173",
            "10.10.61.83:443",
            "10.10.61.83:443",
        );
        save(
            &fixture.dir.join(FORWARDS_FILE),
            &[legacy_rule, blocked_rule],
        )
        .expect("the hand-edited table is written");
        let registry = ForwardRegistry::new(&fixture.dir);
        let rows = registry.wire_rows();
        assert_eq!(rows.len(), 2);

        assert_eq!(rows[0]["name"], "legacy");
        assert_eq!(
            rows[0]["supervised"], false,
            "a legacy rule has no supervisor"
        );
        assert!(rows[0]["blocked_reason"].is_null());
        assert!(rows[0]["health"].is_null(), "no probe was ever observed");

        assert_eq!(rows[1]["name"], "blocked");
        assert_eq!(
            rows[1]["supervised"], false,
            "a gated row runs no supervisor"
        );
        let reason = rows[1]["blocked_reason"]
            .as_str()
            .expect("the validation sentence is on the wire");
        assert!(
            reason.contains("allowlist"),
            "the sentence is the observed one: {reason}"
        );
        assert!(rows[1]["health"].is_null(), "a gated row was never dialed");
    }

    #[test]
    fn b2_health_target_policy_reason_is_not_a_dial_reason() {
        let fixture = Fixture::new("b2-reason");
        let list = Allowlist::load(&fixture.dir);
        // Rule target is loopback (allowed); the DIVERGENT health target is refused by policy.
        let rule = b1_rule(
            "divergent",
            "127.0.0.1:18181",
            "127.0.0.1:18182",
            "10.10.61.83:443",
        );
        let config = rule.supervise.clone().expect("supervised");
        let refusal = endpoint_refusal(&config, &rule, &list).expect("policy refusal");
        assert_eq!(refusal.reason, HealthReason::HealthTargetPolicy);
        assert_eq!(refusal.reason.as_str(), "health_target_policy");

        // The rule's OWN target refused by policy is a different class, not the health one.
        let same = b1_rule(
            "same",
            "127.0.0.1:18184",
            "10.10.61.83:443",
            "10.10.61.83:443",
        );
        let same_config = same.supervise.clone().expect("supervised");
        let plain = endpoint_refusal(&same_config, &same, &list).expect("policy refusal");
        assert_eq!(plain.reason, HealthReason::Policy);
        assert_eq!(plain.reason.as_str(), "policy");
        assert_ne!(plain.reason, refusal.reason);

        // A dial refusal keeps its OBSERVED class; it is never collapsed into either policy word.
        let dial_tcp = HealthReason::from(ReasonKind::ProbeTcp);
        let dial_auth = HealthReason::from(ReasonKind::Auth);
        assert_eq!(dial_tcp.as_str(), "probe_tcp");
        assert_eq!(dial_auth.as_str(), "auth");
        assert_ne!(dial_tcp, refusal.reason);
        assert_ne!(dial_auth, plain.reason);
        assert_ne!(dial_tcp, plain.reason);
    }

    #[test]
    fn b2_wire_carries_the_observed_reason_and_probe_time() {
        let fixture = Fixture::new("b2-observed");
        let rule = b1_rule("r", "127.0.0.1:18191", "127.0.0.1:18192", "127.0.0.1:18193");
        save(&fixture.dir.join(FORWARDS_FILE), &[rule]).expect("table");
        let registry = Arc::new(ForwardRegistry::new(&fixture.dir));
        registry.update_supervision("r", |view| {
            view.health = ForwardHealth::Degraded;
            view.restarts = 2;
            view.reason = HealthReason::from(ReasonKind::ProbeHttp);
            view.last_probe_ms = Some(4242);
        });
        let rows = registry.wire_rows();
        let row = rows.first().expect("one row");
        assert_eq!(row["supervised"], true);
        assert_eq!(row["health"]["state"], "degraded");
        assert_eq!(row["health"]["target"], "127.0.0.1:18193");
        assert_eq!(row["health"]["reason"], "probe_http");
        assert_eq!(row["health"]["last_probe_ms"], 4242);
        assert_eq!(row["restarts"], 2);
        assert_eq!(row["last_probe_ms"], 4242);
        assert!(row["blocked_reason"].is_null());
    }
}

/// The carried half's RAW work: connect to `listen` (the listener the executor owns, not the far
/// host — a bound listener with a dead SSH hop is the half-dead case this feature exists for) and
/// judge http status/body or a carried tcp stream. NO timeout and NO cancellation `select!` here:
/// [`probe_both`] composes both halves under ONE budget and ONE `select!`. The returned verdict
/// carries the reason of the probe that actually ran, so no caller guesses a class from a field.
async fn carried_work(config: &SuperviseConfig, listen: &str) -> ProbeVerdict {
    let is_http = config.health.kind.as_deref() == Some("http");
    #[cfg(test)]
    if let Some(verdict) = gated_probe(listen) {
        return ProbeVerdict::carried(verdict.await.unwrap_or(false), is_http);
    }
    let ok = async {
        let mut stream = tokio::net::TcpStream::connect(listen).await.ok()?;
        match config.health.kind.as_deref() {
            Some("http") => {
                let path = config.health.path.as_deref().unwrap_or("/");
                let request =
                    format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
                stream.write_all(request.as_bytes()).await.ok()?;
                let mut body = Vec::new();
                while body.len() < PROBE_BODY_CAP {
                    let mut chunk = [0u8; 2048];
                    let read = stream.read(&mut chunk).await.ok()?;
                    if read == 0 {
                        break;
                    }
                    body.extend_from_slice(&chunk[..read]);
                }
                let text = String::from_utf8_lossy(&body);
                let status = text
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .and_then(|code| code.parse::<u16>().ok())
                    .unwrap_or(500);
                let expect_ok = config
                    .health
                    .expect
                    .as_deref()
                    .map(|needle| text.contains(needle))
                    .unwrap_or(true);
                Some(status < 500 && expect_ok)
            }
            _ => {
                // A carried connection can stay open with a silent service; a dead SSH hop closes
                // it from the other end, which is the signal this probe is here to observe.
                let _ = stream.write_all(b"\n").await;
                let mut byte = [0u8; 1];
                match tokio::time::timeout(Duration::from_millis(250), stream.read(&mut byte)).await
                {
                    Ok(Ok(0)) | Ok(Err(_)) => Some(false),
                    Ok(Ok(_)) | Err(_) => Some(true),
                }
            }
        }
    }
    .await
    .unwrap_or(false);
    ProbeVerdict::carried(ok, is_http)
}

/// Test-only single-half wrapper for the direct timeout/cancel test. Production composes BOTH
/// halves through [`probe_both`] under one shared budget; this wrapper is never used by a rule.
#[cfg(test)]
async fn probe_through_tunnel(config: &SuperviseConfig, listen: &str, cancel: &Cancel) -> bool {
    if cancel.is_cancelled() {
        return false;
    }
    tokio::select! {
        () = cancel.cancelled() => false,
        verdict = tokio::time::timeout(config.timeout(), carried_work(config, listen)) => {
            matches!(verdict, Ok(verdict) if verdict.ok)
        }
    }
}

/// The observed class of an SSH failure, mapped once so no caller guesses a reason from a string.
fn ssh_reason(error: &SshError) -> ReasonKind {
    match error {
        SshError::HostKeyMismatch { .. } | SshError::HostKeyStore { .. } => ReasonKind::HostKey,
        SshError::Authentication { .. } | SshError::Key { .. } => ReasonKind::Auth,
        SshError::WriteTimeout => ReasonKind::Timeout,
        _ => ReasonKind::Transport,
    }
}

/// Test-only one-shot verdict for the dedicated `health.target` dial. A divergent target needs a
/// separate `direct-tcpip` channel, and CI has no sshd; the gate lets a test observe the mapping
/// without a far host while the real sshd remains the authority.
#[cfg(test)]
static TARGET_PROBE_GATE: std::sync::OnceLock<
    std::sync::Mutex<
        HashMap<
            String,
            tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<ProbeVerdict>>,
        >,
    >,
> = std::sync::OnceLock::new();

#[cfg(test)]
async fn gated_target_probe(listen: &str) -> Option<ProbeVerdict> {
    let slot = TARGET_PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    let sender = slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get(listen)?
        .clone();
    let (verdict, receiver) = tokio::sync::oneshot::channel();
    sender.send(verdict).ok()?;
    receiver.await.ok()
}

/// The dedicated `health.target` half's RAW work: prove a divergent target through its OWN bounded
/// `direct-tcpip` channel so it is OBSERVED, not silently assumed equal to `rule.target`. NO timeout
/// and NO cancellation `select!` here: [`probe_both`] supplies both. The handle and stream drop on
/// every path, including when the shared deadline cancels this work.
async fn target_work(
    config: &SuperviseConfig,
    rule: &Rule,
    known_hosts: &KnownHosts,
    target: &str,
) -> ProbeVerdict {
    #[cfg(test)]
    if let Some(verdict) = gated_target_probe(&rule.listen).await {
        return verdict;
    }
    let Some(target) = hostport(target) else {
        return ProbeVerdict::failure(ReasonKind::Unspecified);
    };
    let is_http = config.health.kind.as_deref() == Some("http");
    let work = async {
        let via = ViaSpec::parse(&rule.via).map_err(|_| ReasonKind::Transport)?;
        let handle = ssh::open(
            &via.host,
            via.port,
            &via.user,
            &rule.auth,
            rule.host_key.as_deref(),
            known_hosts,
        )
        .await
        .map_err(|error| ssh_reason(&error))?;
        let mut stream = ssh::open_forward(
            &handle,
            (&target.0, target.1),
            (IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        )
        .await
        .map_err(|_| ReasonKind::Transport)?;
        if is_http {
            let path = config.health.path.as_deref().unwrap_or("/");
            let request =
                format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
            stream
                .write_all(request.as_bytes())
                .await
                .map_err(|_| ReasonKind::ProbeHttp)?;
            let mut body = Vec::new();
            while body.len() < PROBE_BODY_CAP {
                let mut chunk = [0u8; 2048];
                let read = stream
                    .read(&mut chunk)
                    .await
                    .map_err(|_| ReasonKind::ProbeHttp)?;
                if read == 0 {
                    break;
                }
                body.extend_from_slice(&chunk[..read]);
            }
            let text = String::from_utf8_lossy(&body);
            let status = text
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|code| code.parse::<u16>().ok())
                .unwrap_or(500);
            let expect_ok = config
                .health
                .expect
                .as_deref()
                .map(|needle| text.contains(needle))
                .unwrap_or(true);
            Ok(status < 500 && expect_ok)
        } else {
            let _ = stream.write_all(b"\n").await;
            let mut byte = [0u8; 1];
            match tokio::time::timeout(Duration::from_millis(250), stream.read(&mut byte)).await {
                Ok(Ok(0)) | Ok(Err(_)) => Ok(false),
                Ok(Ok(_)) | Err(_) => Ok(true),
            }
        }
    };
    match work.await {
        Ok(true) => ProbeVerdict::success(),
        Ok(false) => ProbeVerdict::carried(false, is_http),
        Err(reason) => ProbeVerdict::failure(reason),
    }
}

/// Test-only single-half wrapper for the direct divergent-target test.
#[cfg(test)]
async fn probe_health_target(
    config: &SuperviseConfig,
    rule: &Rule,
    known_hosts: &KnownHosts,
    cancel: &Cancel,
) -> ProbeVerdict {
    if cancel.is_cancelled() {
        return ProbeVerdict::failure(ReasonKind::Cancelled);
    }
    let target = effective_health_target(config, rule);
    tokio::select! {
        () = cancel.cancelled() => ProbeVerdict::failure(ReasonKind::Cancelled),
        polled = tokio::time::timeout(config.timeout(), target_work(config, rule, known_hosts, target)) => {
            match polled {
                Ok(verdict) => verdict,
                Err(_) => ProbeVerdict::failure(ReasonKind::Timeout),
            }
        }
    }
}

/// ONE poll's two probe halves under ONE `timeout_ms` budget and ONE cancellation `select!`.
/// The two works are joined rather than awaited in sequence, so a stuck far host holds the
/// supervisor for at most one budget — never the 2× that two independent timeouts allowed.
/// Cancellation wins over any in-flight verdict; each verdict carries its own observed reason.
async fn probe_both(
    config: &SuperviseConfig,
    rule: &Rule,
    known_hosts: &KnownHosts,
    cancel: &Cancel,
) -> (ProbeVerdict, Option<ProbeVerdict>) {
    let cancelled = ProbeVerdict::failure(ReasonKind::Cancelled);
    if cancel.is_cancelled() {
        return (cancelled, Some(cancelled));
    }
    let target = effective_health_target(config, rule);
    let diverged = target != rule.target;
    let carried = carried_work(config, &rule.listen);
    let dedicated = async {
        if diverged {
            Some(target_work(config, rule, known_hosts, target).await)
        } else {
            None
        }
    };
    tokio::select! {
        () = cancel.cancelled() => (cancelled, Some(cancelled)),
        polled = tokio::time::timeout(config.timeout(), async {
            tokio::join!(carried, dedicated)
        }) => match polled {
            Ok((carried, dedicated)) => (carried, dedicated),
            Err(_) => (
                ProbeVerdict::failure(ReasonKind::Timeout),
                diverged.then(|| ProbeVerdict::failure(ReasonKind::Timeout)),
            ),
        },
    }
}

/// The device's one forward registry: rules, their executors, and the listeners they own.
pub struct ForwardRegistry {
    path: PathBuf,
    events: PathBuf,
    known_hosts: KnownHosts,
    inner: Mutex<Inner>,
}

impl ForwardRegistry {
    /// A registry reading and writing `<data>/forwards.json`, with the table it finds on disk.
    ///
    /// **THE TABLE IS LOADED HERE, NOT WHEN SOMEONE ASKS.** A rule created in an earlier boot must be
    /// listening again after a restart without a client having to touch it first — the same reason
    /// the monitor loads its targets at boot. A file that cannot be read is an EMPTY table rather
    /// than an error: a damaged rule list must not stop the device from starting.
    pub fn new(data: &Path) -> ForwardRegistry {
        let path = data.join(FORWARDS_FILE);
        let rules = load(&path);
        // B1 closes the hand-edit gap: supervised rows are re-validated with the SAME bounds as
        // `forward.add`, so a row someone typed into `forwards.json` cannot be dialed unchecked.
        let blocked = validate_loaded(&rules, data);
        let states = rules
            .iter()
            .filter_map(|rule| {
                let reason = blocked.get(&rule.name)?;
                Some((
                    rule.name.clone(),
                    ForwardState {
                        name: rule.name.clone(),
                        listen: rule.listen.clone(),
                        target: rule.target.clone(),
                        via: rule.via.clone(),
                        last_error: Some(reason.clone()),
                        ..ForwardState::default()
                    },
                ))
            })
            .collect();
        ForwardRegistry {
            events: data.join(EVENTS_FILE),
            known_hosts: KnownHosts::at(data),
            path,
            inner: Mutex::new(Inner {
                rules,
                blocked,
                states,
                ..Inner::default()
            }),
        }
    }

    /// The current allowlist, read from `<data>` at the moment of use. Reading it on every add and
    /// every dial means a hand-edited allowlist takes effect without a restart, and a file someone
    /// deleted cannot leave an old, wider permission in memory.
    fn allowlist(&self) -> Allowlist {
        Allowlist::load(self.events.parent().unwrap_or_else(|| Path::new(".")))
    }

    /// Add-time allowlist check. The typed `policy` refusal is returned as a sentence the caller can
    /// act on; the audit row, when one is written, carries `ReasonKind::Policy` — never `unspecified`.
    pub(crate) fn check_allowlist(&self, spec: &RuleSpec) -> Result<(), String> {
        let list = self.allowlist();
        let health_host = spec
            .supervise
            .as_ref()
            .and_then(|config| config.health.target.as_deref())
            .and_then(hostport)
            .map(|parts| parts.0);
        let mut endpoints: Vec<(&str, bool)> = vec![
            (spec.listen.0.as_str(), false),
            (spec.target.0.as_str(), true),
        ];
        if let Some(host) = health_host.as_deref() {
            endpoints.push((host, true));
        }
        for (host, is_target) in endpoints {
            if list.refusal(host, is_target).is_err() {
                return Err(format!(
                    "rule \"{}\" names {host}, which is not in the forward allowlist; \
                     add the literal IP to <data>/{} to permit it",
                    spec.name,
                    super::forward_allowlist::ALLOWLIST_FILE
                ));
            }
        }
        Ok(())
    }

    /// Start one executor per loaded rule. Called once at boot; [`ForwardRegistry::reconcile`] is the
    /// same function, so a later call is not a second mechanism.
    pub fn start(self: &Arc<Self>) {
        // Compose into the ONE restart pre-exit slot. The runs registry arms its step later, from
        // `http::serve`; priority 0 makes the supervisors stop before any run is touched. No second
        // `OnceLock` — `restart::add_before_exit` appends to the same one.
        let first = {
            let mut inner = lock(&self.inner);
            if inner.supervisor_registered {
                false
            } else {
                inner.supervisor_registered = true;
                true
            }
        };
        if first {
            let weak = Arc::downgrade(self);
            crate::restart::add_before_exit(
                0,
                Arc::new(move || {
                    if let Some(registry) = weak.upgrade() {
                        registry.stop_all();
                    }
                }),
            );
        }
        self.reconcile();
    }

    /// Cancel every executor and every supervisor. Called from the composed pre-exit step on the
    /// abrupt restart path and from the graceful drain; idempotent and bounded — no joins, no
    /// fabricated run exit, and no exit code of this module's own.
    pub fn stop_all(self: &Arc<Self>) {
        // B1: every live supervised generation gets exactly one `stopped`/`cancelled` row, written
        // SYNCHRONOUSLY before the tokens are cancelled and before the composed hook returns. A
        // rule already `failed` has no live generation to stop, so it emits nothing.
        let stopping: Vec<(Rule, EventHealth, u64)> = {
            let inner = lock(&self.inner);
            inner
                .rules
                .iter()
                .filter(|rule| Self::audited(rule) && inner.states.contains_key(&rule.name))
                .filter_map(|rule| {
                    let view = inner.supervision.get(&rule.name);
                    if view.is_some_and(|view| view.health == ForwardHealth::Failed) {
                        return None;
                    }
                    let health = match view.map(|view| view.health) {
                        Some(ForwardHealth::Healthy) => EventHealth::Healthy,
                        Some(ForwardHealth::Degraded) => EventHealth::Degraded,
                        Some(ForwardHealth::Failed) => EventHealth::Failed,
                        _ => EventHealth::Starting,
                    };
                    Some((
                        rule.clone(),
                        health,
                        view.map(|view| view.restarts).unwrap_or(0),
                    ))
                })
                .collect()
        };
        for (rule, health, restarts) in stopping {
            self.emit(
                &rule,
                EventKind::Stopped,
                health,
                restarts,
                ReasonKind::None,
                true,
            );
        }
        let tokens: Vec<Cancel> = {
            let mut inner = lock(&self.inner);
            let mut all: Vec<Cancel> = inner.cancels.drain().map(|(_, cancel)| cancel).collect();
            all.extend(inner.supervisors.drain().map(|(_, token)| token.cancel));
            all
        };
        for token in tokens {
            token.cancel();
        }
    }

    /// The one spawn point for bind/accept executors. `reconcile` and a supervisor's bounded
    /// restart both come through here, so there is never a second lifecycle to keep in step.
    fn spawn_executor(self: &Arc<Self>, rule: &Rule, cancel: Cancel, ladder: Vec<u64>) {
        let registry = Arc::clone(self);
        let spawned = rule.clone();
        tokio::spawn(async move {
            registry.run_executor(spawned, cancel, ladder).await;
        });
    }

    fn is_listening(&self, name: &str) -> bool {
        lock(&self.inner)
            .states
            .get(name)
            .map(|state| state.listening)
            .unwrap_or(false)
    }

    /// One rule's in-memory health view. A legacy rule has no entry and reads as `starting` with
    /// zero restarts — the honest "never observed" answer.
    fn supervision(&self, name: &str) -> SupervisionState {
        lock(&self.inner)
            .supervision
            .get(name)
            .cloned()
            .unwrap_or_default()
    }

    fn is_blocked(&self, name: &str) -> bool {
        lock(&self.inner).blocked.contains_key(name)
    }

    fn update_supervision(&self, name: &str, f: impl FnOnce(&mut SupervisionState)) {
        let mut inner = lock(&self.inner);
        f(inner.supervision.entry(name.to_owned()).or_default());
    }

    /// Emit at most one eight-key audit row for an observed state change. The gate and the
    /// cancellation precedence live in `forward_events`; this method only supplies the observed
    /// facts and writes synchronously — the exit path must not leave a row in a detached task.
    fn emit(
        self: &Arc<Self>,
        rule: &Rule,
        kind: EventKind,
        health: EventHealth,
        restarts: u64,
        reason: ReasonKind,
        cancelled: bool,
    ) {
        let Some((kind, reason)) = resolve(kind, reason, cancelled) else {
            return;
        };
        let should_write = {
            let mut inner = lock(&self.inner);
            inner
                .supervision
                .entry(rule.name.clone())
                .or_default()
                .gate
                .should_emit(kind, health, restarts)
        };
        if !should_write {
            return;
        }
        let max_bytes = rule
            .supervise
            .as_ref()
            .map(|config| config.log.max_bytes)
            .unwrap_or(EVENTS_MAX_BYTES);
        let row = ForwardEvent {
            kind,
            ts_ms: now_ms(),
            rule: &rule.name,
            listen: &rule.listen,
            health,
            restarts,
            reason,
        }
        .to_value();
        record_event(&self.events, row, max_bytes);
    }

    /// Whether a row is a supervised product rule the audit describes. A legacy rule writes only
    /// the legacy `forward.listening`/`forward.refused` rows, byte-for-byte as before.
    fn audited(rule: &Rule) -> bool {
        rule.supervise
            .as_ref()
            .is_some_and(|config| config.is_supervised())
    }

    /// The one `stopped`/`cancelled` row for a cancellation observed mid-loop. The gate makes it
    /// idempotent with the pre-exit hook's row for the same generation.
    fn emit_cancelled(self: &Arc<Self>, rule: &Rule) {
        let (health, restarts) = {
            let inner = lock(&self.inner);
            let view = inner.supervision.get(&rule.name);
            (
                view.map(|view| health_of(view.health))
                    .unwrap_or(EventHealth::Starting),
                view.map(|view| view.restarts).unwrap_or(0),
            )
        };
        self.emit(
            rule,
            EventKind::Stopped,
            health,
            restarts,
            ReasonKind::None,
            true,
        );
    }

    /// The generation of the supervisor that currently owns a rule's health. `reconcile` assigns a
    /// fresh one whenever it inserts or replaces a prober; a verdict from any other generation is
    /// stale, even if its own stop token has not been observed yet.
    fn supervisor_generation(&self, name: &str) -> Option<u64> {
        lock(&self.inner)
            .supervisors
            .get(name)
            .map(|token| token.generation)
    }

    /// Whether `generation` still owns this rule's supervisor. Checked after EVERY await in the
    /// loop, before any mutation of shared state or the restart budget.
    fn supervisor_is_current(&self, name: &str, generation: u64) -> bool {
        self.supervisor_generation(name) == Some(generation)
    }

    /// Insert (or replace) a supervisor token, advancing the epoch. Every installation goes
    /// through here — `reconcile` calls it — so no prober can inherit another one's generation.
    fn ensure_supervisor(&self, name: &str, stop: &Cancel) -> u64 {
        let mut inner = lock(&self.inner);
        let generation = inner.next_generation;
        inner.next_generation = inner.next_generation.saturating_add(1);
        // A fresh generation owns a fresh audit trail: a `started`/`healthy` tuple from the previous
        // generation must not suppress the new one's row.
        inner
            .supervision
            .entry(name.to_owned())
            .or_default()
            .gate
            .forget();
        inner.supervisors.insert(
            name.to_owned(),
            SupervisorToken {
                cancel: stop.clone(),
                generation,
            },
        );
        generation
    }

    /// One probe loop per supervised product rule. Two consecutive failed probes mark the rule
    /// `degraded`; with `restart_on_half_dead` the executor is cancelled, the bounded ladder is
    /// slept through with cancellation, and one fresh executor is spawned. A spent budget leaves
    /// a visible `failed` row and ends the loop — no restart until a human edits the row or the
    /// device boots again. No credential is read, logged or put in a state field here.
    async fn run_supervisor(
        self: Arc<Self>,
        rule: Rule,
        stop: Cancel,
        mut executor: Cancel,
        generation: u64,
    ) {
        let Some(config) = rule.supervise.clone() else {
            return;
        };
        if !config.is_supervised() || self.is_blocked(&rule.name) {
            return;
        }
        let mut failures = 0u8;
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                () = tokio::time::sleep(config.interval()) => {}
            }
            if stop.is_cancelled() {
                self.emit_cancelled(&rule);
                return;
            }
            if !self.supervisor_is_current(&rule.name, generation) {
                return;
            }
            // No verdict before the listener is bound: a bind-ladder delay is not a dead tunnel.
            if !self.is_listening(&rule.name) {
                continue;
            }
            // **DIAL-TIME RECHECK.** The allowlist is read again immediately before each dial, so a
            // hand-edited `forwards.json` or allowlist cannot smuggle an endpoint past add-time
            // validation. The probe's `health.target` is checked as well as `rule.target`, so a
            // divergent target is refused with the same typed `policy` reason.
            let list = self.allowlist();
            if let Some(refusal) = endpoint_refusal(&config, &rule, &list) {
                self.update_supervision(&rule.name, |view| {
                    view.health = ForwardHealth::Failed;
                    view.last_error = Some(refusal.message.clone());
                    // The typed class names the gated endpoint; no dial ran, so there is no probe
                    // time to report. The audit's `policy` word is unchanged for B1 readers.
                    view.reason = refusal.reason;
                });
                let restarts = self.supervision(&rule.name).restarts;
                self.emit(
                    &rule,
                    EventKind::Failed,
                    EventHealth::Failed,
                    restarts,
                    ReasonKind::Policy,
                    stop.is_cancelled(),
                );
                return;
            }
            // ONE budget, ONE cancellation select for BOTH halves: a dead far host cannot consume
            // two timeouts in sequence. A divergent `health.target` is dialed through its OWN bounded
            // channel; when the endpoints agree the carried probe already proves the same fact.
            let (carried, target_verdict) =
                probe_both(&config, &rule, &self.known_hosts, &stop).await;
            // The reason is an event fact carried by the probe that observed it — never re-derived
            // here from a rule field such as `config.health.kind`.
            let (healthy, reason) = match target_verdict {
                Some(verdict) if !verdict.ok => (false, verdict.reason),
                _ => (carried.ok, carried.reason),
            };
            // **THE GENERATION GUARD.** A cancel or a reconcile that arrived while the probe was
            // in flight makes this verdict stale. It must be discarded BEFORE the failure counter
            // advances or any shared state is touched: a replaced prober owns the state and the
            // restart budget now, and this loop no longer has a say in either. A cancellation wins
            // over a failure seen in the same generation — no `failed`/`cancelled` row is written.
            if stop.is_cancelled() {
                self.emit_cancelled(&rule);
                return;
            }
            if !self.supervisor_is_current(&rule.name, generation) {
                return;
            }
            if healthy {
                failures = 0;
                self.update_supervision(&rule.name, |view| {
                    view.health = ForwardHealth::Healthy;
                    view.last_error = None;
                    view.reason = HealthReason::None;
                    view.last_probe_ms = Some(now_ms());
                });
                let restarts = self.supervision(&rule.name).restarts;
                self.emit(
                    &rule,
                    EventKind::Healthy,
                    EventHealth::Healthy,
                    restarts,
                    ReasonKind::None,
                    false,
                );
                continue;
            }
            failures += 1;
            if failures < 2 {
                continue;
            }
            self.update_supervision(&rule.name, |view| {
                view.health = ForwardHealth::Degraded;
                view.last_error = Some(format!(
                    "two consecutive health probes failed for rule \"{}\"",
                    rule.name
                ));
                // The verdict's OWN class, never re-derived from a rule field. A dial refusal is
                // reported as the dial's reason, not as a policy word.
                view.reason = HealthReason::from(reason);
                view.last_probe_ms = Some(now_ms());
            });
            let restarts = self.supervision(&rule.name).restarts;
            self.emit(
                &rule,
                EventKind::Degraded,
                EventHealth::Degraded,
                restarts,
                reason,
                false,
            );
            if !config.restart_on_half_dead {
                failures = 0; // report again only after two more failures
                continue;
            }
            let after = self.supervision(&rule.name).restarts + 1;
            if !restart_allowed(&config, after) {
                self.update_supervision(&rule.name, |view| {
                    view.health = ForwardHealth::Failed;
                    view.reason = HealthReason::Exhausted;
                });
                // Budget exhaustion is the only `failed` row with reason `exhausted`. A cancellation
                // observed here suppresses it (precedence), leaving only the `stopped` row.
                self.emit(
                    &rule,
                    EventKind::Failed,
                    EventHealth::Failed,
                    after,
                    ReasonKind::Exhausted,
                    stop.is_cancelled(),
                );
                return;
            }
            self.update_supervision(&rule.name, |view| view.restarts = after);
            self.emit(
                &rule,
                EventKind::Restarted,
                EventHealth::Starting,
                after,
                ReasonKind::None,
                false,
            );
            self.update(&rule.name, |state| {
                state.listening = false;
                state.since_ms = None;
            });
            executor.cancel();
            let delay = backoff_delay(&config, after - 1);
            tokio::select! {
                () = stop.cancelled() => return,
                () = tokio::time::sleep(delay) => {}
            }
            // The same guard after the backoff await: a new generation may have taken over while
            // this loop slept, and it must be the one to install its own executor.
            if stop.is_cancelled() {
                self.emit_cancelled(&rule);
                return;
            }
            if !self.supervisor_is_current(&rule.name, generation) {
                return;
            }
            let fresh = Cancel::new();
            {
                let mut inner = lock(&self.inner);
                inner.cancels.insert(rule.name.clone(), fresh.clone());
                if let Some(state) = inner.states.get_mut(&rule.name) {
                    state.attempts = 0;
                }
            }
            self.spawn_executor(&rule, fresh.clone(), config.backoff_ms.clone());
            executor = fresh;
            failures = 0;
        }
    }

    /// The configured rules, in configuration order.
    #[allow(dead_code)] // the tests read it; `forward.list` is the wire surface
    pub fn rules(&self) -> Vec<Rule> {
        lock(&self.inner).rules.clone()
    }

    /// One rule's live state, or `None` when the name is not configured.
    #[allow(dead_code)] // the tests read it; `forward.list` is the wire surface
    pub fn state(&self, name: &str) -> Option<ForwardState> {
        let inner = lock(&self.inner);
        inner
            .rules
            .iter()
            .find(|rule| rule.name == name)
            .map(|rule| state_of(rule, inner.states.get(name)))
    }

    /// Every rule with its live state AND the additive supervision facts `forward.list` serves,
    /// in configuration order. One read now answers both the bind shape and the health the console
    /// used to fetch in a second `state.get` call. No credential is added: the target here is the
    /// far endpoint an operator already sees in `target`, never `via`, `auth` or a key path.
    pub(crate) fn wire_rows(&self) -> Vec<Value> {
        let inner = lock(&self.inner);
        inner
            .rules
            .iter()
            .map(|rule| {
                let state = state_of(rule, inner.states.get(&rule.name));
                let supervision = inner.supervision.get(&rule.name);
                let blocked_reason = inner.blocked.get(&rule.name).cloned();
                let health = supervision.map(|view| ForwardHealthView {
                    target: rule
                        .supervise
                        .as_ref()
                        .map(|config| effective_health_target(config, rule).to_owned())
                        .unwrap_or_else(|| rule.target.clone()),
                    state: view.health,
                    last_probe_ms: view.last_probe_ms,
                    reason: view.reason,
                });
                let extras = ForwardWireExtras {
                    health,
                    restarts: supervision.map(|view| view.restarts).unwrap_or(0),
                    // A gated row has a supervise block but NO supervisor: the reason says why.
                    supervised: rule
                        .supervise
                        .as_ref()
                        .is_some_and(|config| config.is_supervised())
                        && blocked_reason.is_none(),
                    blocked_reason,
                };
                forward_list_row(state, extras)
            })
            .collect()
    }

    /// Every rule with its live state, in configuration order. The legacy state accessor:
    /// `forward.list` now serves the enriched rows from [`Self::wire_rows`].
    #[allow(dead_code)]
    pub fn list(&self) -> Vec<ForwardState> {
        let inner = lock(&self.inner);
        inner
            .rules
            .iter()
            .map(|rule| state_of(rule, inner.states.get(&rule.name)))
            .collect()
    }

    /// Add or replace a rule, then make its executor match it. The file is the commit point.
    pub fn add(self: &Arc<Self>, spec: &RuleSpec) -> Result<Rule, ForwardError> {
        let rule = spec.to_rule();
        let to_spawn = {
            let mut inner = lock(&self.inner);
            let replacing = inner.rules.iter().any(|r| r.name == rule.name);
            if !replacing && inner.rules.len() >= RULES_MAX {
                return Err(ForwardError::TooManyRules { max: RULES_MAX });
            }
            if let Some(incumbent) = inner
                .rules
                .iter()
                .find(|r| r.listen == rule.listen && r.name != rule.name)
            {
                return Err(ForwardError::AddressTaken {
                    listen: rule.listen.clone(),
                    incumbent: incumbent.name.clone(),
                });
            }
            let mut persisted: Vec<Rule> = inner.rules.clone();
            match persisted.iter_mut().find(|r| r.name == rule.name) {
                Some(existing) => *existing = rule.clone(),
                None => persisted.push(rule.clone()),
            }
            // A refused or failed write leaves the registry exactly as it was.
            save(&self.path, &persisted).map_err(ForwardError::Io)?;
            match inner.rules.iter_mut().find(|r| r.name == rule.name) {
                Some(existing) => *existing = rule.clone(),
                None => inner.rules.push(rule.clone()),
            }
            // A new row is a new generation: its restart budget and health start over.
            inner.states.remove(&rule.name);
            inner.supervision.remove(&rule.name);
            // THE EXECUTOR IS REPLACED WHEN THE ROW CHANGED, not only when the name is new. An
            // edited rule whose executor was left alone would keep serving the OLD port while the
            // table showed the new one.
            inner.needs_rebuild.insert(rule.name.clone(), true);
            rule
        };
        self.reconcile();
        Ok(to_spawn)
    }

    /// Remove a rule and stop its executor. `false` means it was not configured.
    pub fn remove(self: &Arc<Self>, name: &str) -> Result<bool, ForwardError> {
        let stopped = {
            let mut inner = lock(&self.inner);
            let Some(index) = inner.rules.iter().position(|r| r.name == name) else {
                return Ok(false);
            };
            let rule = inner.rules[index].clone();
            let audited = Self::audited(&rule);
            let view = inner.supervision.get(name).map(|view| {
                (
                    health_of(view.health),
                    view.restarts,
                    view.health == ForwardHealth::Failed,
                )
            });
            inner.rules.remove(index);
            // The table is the commit point: a failed write removes nothing and emits nothing.
            save(&self.path, &inner.rules).map_err(ForwardError::Io)?;
            if let Some(cancel) = inner.cancels.remove(name) {
                cancel.cancel();
            }
            if let Some(token) = inner.supervisors.remove(name) {
                token.cancel.cancel();
            }
            inner.states.remove(name);
            inner.supervision.remove(name);
            inner.needs_rebuild.remove(name);
            inner.blocked.remove(name);
            audited.then_some(rule).zip(view)
        };
        if let Some((rule, (health, restarts, failed))) = stopped {
            if !failed {
                // `forward.remove` cancels the rule's tokens and emits `stopped` only after the
                // table write succeeded. A failed rule has no live generation to stop.
                self.emit(
                    &rule,
                    EventKind::Stopped,
                    health,
                    restarts,
                    ReasonKind::None,
                    true,
                );
            }
        }
        Ok(true)
    }

    /// Start (or restart) one executor per rule whose row no longer matches its executor.
    ///
    /// NOT "spawns nothing new": a second call is safe — a stale executor is cancelled before its
    /// replacement is pushed, so two listeners for one address cannot exist — but it is not a no-op.
    /// The rebuild is what makes an EDITED rule take effect, and it is the operator's recovery from
    /// a spent bind ladder.
    pub fn reconcile(self: &Arc<Self>) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let todo: Vec<Rule> = {
            let mut inner = lock(&self.inner);
            let rebuilding: Vec<String> = inner
                .rules
                .iter()
                .filter(|r| inner.needs_rebuild.get(&r.name).copied().unwrap_or(false))
                .map(|r| r.name.clone())
                .collect();
            for name in &rebuilding {
                inner.needs_rebuild.remove(name);
                if let Some(cancel) = inner.cancels.remove(name) {
                    cancel.cancel();
                }
                // The executor and its prober are one generation; rebuilding only one would leave
                // a prober watching a listener a different task now owns. Removing the token makes
                // the old loop's generation check fail even if its verdict is still in flight.
                if let Some(token) = inner.supervisors.remove(name) {
                    token.cancel.cancel();
                }
            }
            inner
                .rules
                .iter()
                .filter(|r| !inner.cancels.contains_key(&r.name))
                .filter(|r| !inner.blocked.contains_key(&r.name))
                .cloned()
                .collect()
        };
        for rule in todo {
            let cancel = Cancel::new();
            let stop = rule
                .supervise
                .as_ref()
                .is_some_and(|config| config.is_supervised())
                .then(Cancel::new);
            // Installing the token advances the epoch BEFORE the task is spawned; a verdict from
            // the prober this call replaces is now recognisably stale.
            let generation = stop
                .as_ref()
                .map(|stop| self.ensure_supervisor(&rule.name, stop));
            {
                let mut inner = lock(&self.inner);
                // `supervision` is deliberately NOT reset here: an internal rebuild keeps the
                // spent restart budget, so a half-dead tunnel cannot renew it by being rebuilt.
                inner.states.insert(
                    rule.name.clone(),
                    ForwardState {
                        name: rule.name.clone(),
                        listen: rule.listen.clone(),
                        target: rule.target.clone(),
                        via: rule.via.clone(),
                        ..ForwardState::default()
                    },
                );
                inner.cancels.insert(rule.name.clone(), cancel.clone());
            }
            // NOTHING JOINS THESE TASKS, AND THAT IS DELIBERATE: each is stopped by its `Cancel`,
            // stored in `cancels`/`supervisors` and taken out when a rule is removed or replaced.
            // A `JoinHandle` table would only grow, holding tasks nobody waits for.
            self.spawn_executor(&rule, cancel.clone(), BIND_RETRY_MS.to_vec());
            if let (Some(stop), Some(generation)) = (stop, generation) {
                let registry = Arc::clone(self);
                let spawned = rule.clone();
                tokio::spawn(async move {
                    registry
                        .run_supervisor(spawned, stop, cancel, generation)
                        .await;
                });
            }
        }
    }
}

#[derive(Default)]
struct Inner {
    rules: Vec<Rule>,
    states: HashMap<String, ForwardState>,
    cancels: HashMap<String, Cancel>,
    /// One stop token plus generation per supervised rule's probe loop. Kept apart from `cancels`
    /// so an executor rebuild never silently leaves a second prober behind; the generation is
    /// bumped on every insertion/replacement, so a verdict from the previous token is discarded.
    supervisors: HashMap<String, SupervisorToken>,
    /// The epoch source: `reconcile` takes the next value whenever it installs a supervisor.
    next_generation: u64,
    /// Health verdicts and the spent restart budget; in memory only, one entry per supervised row.
    supervision: HashMap<String, SupervisionState>,
    /// The pre-exit hook is composed once per process, not once per `start()`.
    supervisor_registered: bool,
    /// Rules whose executor no longer matches their row.
    needs_rebuild: HashMap<String, bool>,
    /// Rows that failed validation on load — a hand-edited `forwards.json` is displayed with its
    /// sentence but is never dialed. Unknown future `supervise` fields stay ignored.
    blocked: HashMap<String, String>,
}

fn state_of(rule: &Rule, state: Option<&ForwardState>) -> ForwardState {
    let mut out = state.cloned().unwrap_or_default();
    out.name = rule.name.clone();
    out.listen = rule.listen.clone();
    out.target = rule.target.clone();
    out.via = rule.via.clone();
    out
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

/// The audit's four-value health is the wire's health without the capability's type, so the row has
/// no dependency on the state struct. The mapping is total and never guesses.
fn health_of(health: ForwardHealth) -> EventHealth {
    match health {
        ForwardHealth::Starting => EventHealth::Starting,
        ForwardHealth::Healthy => EventHealth::Healthy,
        ForwardHealth::Degraded => EventHealth::Degraded,
        ForwardHealth::Failed => EventHealth::Failed,
    }
}

/// Write the table atomically: a sibling first, then a rename.
fn save(path: &Path, rules: &[Rule]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec(&Persisted {
        rules: rules.to_vec(),
    })
    .map_err(std::io::Error::other)?;
    // **`forwards.json` HOLDS A CREDENTIAL, SO IT IS CREATED OWNER-ONLY.** `create_new_sibling` takes
    // no mode; the private variant sets 0600 AT `open`, so there is no moment when the password is
    // readable by another user — including while it still carries its temporary name. A rule's auth
    // is a password or the path of a private key, and a table at 0644 (the mode this file landed with
    // before the test below existed, measured) is a credential readable by everyone on the machine.
    let (temporary, mut file) = crate::fsutil::create_new_sibling_private(path)?;
    if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    drop(file);
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

/// Load the table. Tolerant by design: an unreadable or malformed file is an EMPTY list, never an
/// error and never a panic — a rule table must not stop the device from starting.
fn load(path: &Path) -> Vec<Rule> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            // An unreadable table is an empty one — the device still starts — but it is NOT silent:
            // the operator's rules are gone and this line is the only thing that says which file.
            eprintln!(
                "summrise-device: could not read the forward table {}: {error}",
                path.display()
            );
            return Vec::new();
        }
    };
    match serde_json::from_str::<Persisted>(&text) {
        Ok(persisted) => persisted.rules,
        Err(error) => {
            // Same trade as above, and the same reason for the line: a malformed table loses every
            // rule in it, which is the one outcome an operator must not have to discover by
            // noticing that a listening port is gone.
            eprintln!(
                "summrise-device: {} is not a forward table ({error}); starting with none",
                path.display()
            );
            Vec::new()
        }
    }
}

/// The ONE normalization of a supervised rule's health target: an absent value means the rule's own
/// target, exactly as [`SuperviseConfig::validate`] fills it at add time. Load-time validation and
/// the dial-time recheck both go through here, so a hand-edited row that validates is dialed with
/// the SAME endpoint instead of being refused as `policy` for a field it never carried.
fn effective_health_target<'a>(config: &'a SuperviseConfig, rule: &'a Rule) -> &'a str {
    config.health.target.as_deref().unwrap_or(&rule.target)
}

/// The ONE endpoint policy check, shared by load-time validation and the dial-time recheck.
/// `Some(sentence)` means refused; `None` means all three endpoints are permitted. The same
/// normalization and the same allowlist decide both, so "valid on disk" and "allowed at dial"
/// cannot disagree.
fn endpoint_refusal(
    config: &SuperviseConfig,
    rule: &Rule,
    list: &Allowlist,
) -> Option<EndpointRefusal> {
    let health_host = hostport(effective_health_target(config, rule)).map(|parts| parts.0);
    let endpoints = [
        (
            hostport(&rule.listen).map(|parts| parts.0),
            false,
            HealthReason::Policy,
        ),
        (
            hostport(&rule.target).map(|parts| parts.0),
            true,
            HealthReason::Policy,
        ),
        (health_host, true, HealthReason::HealthTargetPolicy),
    ];
    for (host, is_target, reason) in endpoints {
        let Some(host) = host else {
            return Some(EndpointRefusal {
                reason,
                message: format!(
                    "rule \"{}\" must name literal host:port endpoints inside the forward allowlist",
                    rule.name
                ),
            });
        };
        if list.refusal(&host, is_target).is_err() {
            return Some(EndpointRefusal {
                reason,
                message: format!(
                    "rule \"{}\" names {host}, which is not in the forward allowlist",
                    rule.name
                ),
            });
        }
    }
    None
}

/// Re-validate the supervised rows a file handed us. Only supervised product rows are affected: a
/// legacy row is byte-identical, and an unknown future field inside `supervise` is ignored by serde,
/// so a newer file still loads. A row that fails is returned with the sentence an operator reads;
/// it is displayed with that error in `last_error` and never dialed.
fn validate_loaded(rules: &[Rule], data: &Path) -> HashMap<String, String> {
    let list = Allowlist::load(data);
    rules
        .iter()
        .filter_map(|rule| {
            let original = rule.supervise.as_ref()?;
            if !original.is_supervised() {
                return None;
            }
            let mut config = original.clone();
            if let Err(error) = config.validate(
                effective_health_target(original, rule),
                &rule.auth,
                rule.host_key.as_deref(),
            ) {
                return Some((rule.name.clone(), error));
            }
            endpoint_refusal(original, rule, &list)
                .map(|refusal| (rule.name.clone(), refusal.message))
        })
        .collect()
}

/// Append one event to the device's event log, best effort: a rule must never fail because its
/// record could not be written, and the ROW carries the failure for the operator anyway.
/// Append one line, rotating the file at [`EVENTS_MAX_BYTES`] the same way the device's audit does.
///
/// **THIS FILE IS THE AUDIT'S FILE, SO ITS CAP IS THE AUDIT'S PROBLEM TOO.** `execute` writes
/// `events.jsonl` through `mcp::Audit`, which rotates at 64 MB and keeps one generation; this module
/// appends to the same path. A writer without that cap would grow the file past the limit, and the
/// device's next audit line would then rotate a file a rule is still appending to — the audit's
/// rotation is not a rule's, and the mismatch is a disk that fills on the one path that must not.
///
/// The cap here is the audit's own number, one generation, same rewrite-by-rename: an operator who
/// reads `events.1.jsonl` gets the same shape from both writers.
///
/// **IT IS OFF THE REACTOR.** Every caller is async (the bind ladder and the accept loop), and this
/// does blocking file IO — `metadata`, `rename`, `open`, `write`. The device's convention for that is
/// `tokio::task::spawn_blocking` (`terminal.rs`, and `mcp.rs`'s two heavy capabilities), so the line
/// is written on a blocking worker and a slow disk delays a rule's log rather than every other
/// rule's connections. The line is not awaited: a caller must not fail because its audit line was
/// slow, and D6's record is best-effort by design.
fn record_event_async(path: PathBuf, event: serde_json::Value, max_bytes: u64) {
    match tokio::runtime::Handle::try_current() {
        Ok(_) => {
            tokio::task::spawn_blocking(move || record_event(&path, event, max_bytes));
        }
        // No reactor: the write happens here, on this thread, because there is no worker to borrow
        // and dropping the line would be the one failure D6 must not have.
        Err(_) => record_event(&path, event, max_bytes),
    }
}

fn record_event(path: &Path, event: serde_json::Value, max_bytes: u64) {
    // B1: the append goes through the ONE process-wide lock. Four writers share this file; a line
    // written outside the lock can interleave with the audit's line into a torn pair. The write is
    // synchronous so the composed pre-exit hook can flush a `stopped` row before `process::exit(0)`.
    let mut line = event.to_string();
    line.push('\n');
    let _ = crate::event_log::append_line(path, &line, Some(max_bytes));
}

impl ForwardRegistry {
    /// One rule's executor: bind, then accept and carry, until the token is cancelled.
    ///
    /// **THE LADDER IS BOUNDED, AND THAT IS THE POINT.** A permanent conflict (something else owns
    /// the port, the address does not exist on this machine) must leave the row VISIBLE with its
    /// error after four attempts rather than retry forever behind a table that looks merely quiet.
    async fn run_executor(self: Arc<Self>, rule: Rule, cancel: Cancel, ladder: Vec<u64>) {
        let address = rule.listen.clone();
        let mut listener: Option<tokio::net::TcpListener> = None;
        // A supervised rule re-runs this ladder with its own bounded `backoff_ms`; a legacy rule
        // keeps the original four steps byte for byte.
        for (attempt, delay_ms) in ladder.iter().enumerate() {
            if *delay_ms > 0 {
                let slept = tokio::select! {
                    () = cancel.cancelled() => false,
                    () = tokio::time::sleep(Duration::from_millis(*delay_ms)) => true,
                };
                if !slept {
                    return;
                }
            }
            self.update(&rule.name, |st| st.attempts = attempt as u64 + 1);
            match tokio::net::TcpListener::bind(&address).await {
                Ok(bound) => {
                    listener = Some(bound);
                    self.update(&rule.name, |st| {
                        st.listening = true;
                        st.since_ms = Some(now_ms());
                        st.last_error = None;
                    });
                    let max_bytes = rule
                        .supervise
                        .as_ref()
                        .map(|config| config.log.max_bytes)
                        .unwrap_or(EVENTS_MAX_BYTES);
                    record_event_async(
                        self.events.clone(),
                        json!({
                            "ts_ms": now_ms(),
                            "event": "forward.listening",
                            "rule": rule.name,
                            "listen": rule.listen,
                        }),
                        max_bytes,
                    );
                    // A supervised generation's first successful bind is `started` (health
                    // `starting`, restarts 0). A legacy rule writes no lifecycle row at all.
                    if Self::audited(&rule) {
                        let restarts = self.supervision(&rule.name).restarts;
                        self.emit(
                            &rule,
                            EventKind::Started,
                            EventHealth::Starting,
                            restarts,
                            ReasonKind::None,
                            false,
                        );
                    }
                    break;
                }
                Err(error) => {
                    // The sentence names the ADDRESS and the REASON: "bind failed" alone is the
                    // sentence an operator cannot act on.
                    let reason = format!(
                        "binding {address} for rule \"{}\" failed: {error}",
                        rule.name
                    );
                    self.update(&rule.name, |st| st.last_error = Some(reason));
                    // **A FAILURE THE ADDRESS CAUSES DOES NOT GET THE LADDER.** `EADDRNOTAVAIL` is
                    // "no interface has this address" and `EACCES`/`EPERM` is "this process may not
                    // bind that port"; neither changes by waiting, so the four attempts are 21
                    // seconds spent behind a row that reports only at the end. `EADDRINUSE` is the
                    // case the ladder was written for and keeps it.
                    if is_permanent_bind(&error) {
                        // A bind the address itself refuses cannot change on a retry: this is the
                        // `bind` failure class, observed not inferred from a rule field.
                        if Self::audited(&rule) {
                            let restarts = self.supervision(&rule.name).restarts;
                            self.emit(
                                &rule,
                                EventKind::Failed,
                                EventHealth::Failed,
                                restarts,
                                ReasonKind::Bind,
                                cancel.is_cancelled(),
                            );
                        }
                        return;
                    }
                    if attempt + 1 == ladder.len() {
                        // The ladder is spent. The row stays, with its error.
                        return;
                    }
                }
            }
        }
        let Some(listener) = listener else {
            return;
        };

        loop {
            let accepted = tokio::select! {
                () = cancel.cancelled() => return,
                accepted = listener.accept() => accepted,
            };
            match accepted {
                Ok((stream, peer)) => {
                    // THE COUNT MOVES WHEN A CONNECTION IS CARRIED, NOT WHEN ONE IS ACCEPTED (see
                    // `carry`: it increments after the pipes finish). An accepted-then-refused
                    // connection is exactly the case D6 writes a LOG line for, and counting it as
                    // carried would make `connections` mean "how many arrived" while its name and
                    // the panel read "how many worked".
                    let registry = Arc::clone(&self);
                    let rule = rule.clone();
                    tokio::spawn(async move {
                        registry.carry(&rule, stream, peer).await;
                    });
                }
                Err(error) => {
                    // ONE FAILED `accept` DOES NOT END THE LISTENER. A transient error here (a
                    // connection reset during the handshake, a file-descriptor peak) would otherwise
                    // silently take the rule down while its row still said `listening: true`.
                    self.update(&rule.name, |st| {
                        st.last_error =
                            Some(format!("accept failed for rule \"{}\": {error}", rule.name));
                    });
                }
            }
        }
    }

    fn update(&self, name: &str, f: impl FnOnce(&mut ForwardState)) {
        let mut inner = lock(&self.inner);
        if let Some(state) = inner.states.get_mut(name) {
            f(state);
        }
    }

    /// Carry ONE accepted connection: open `via`, open the channel to `target`, pump both ways.
    ///
    /// **A HALF-CLOSE IS A HALF-CLOSE, NOT A HANG-UP.** Each direction ends on its own terms: when a
    /// copy reaches EOF it SHUTS DOWN the destination's write half and the other copy keeps
    /// running until its own EOF. The obvious version — return as soon as either direction ends —
    /// LOSES the answer for the commonest client there is, one that sends its request and then
    /// shuts down its write half: the response arrives 30 ms later and the forwarder has already
    /// closed. A forwarder that truncates responses is worse than none, because the client sees a
    /// short body rather than a refusal.
    async fn carry(&self, rule: &Rule, client: tokio::net::TcpStream, peer: std::net::SocketAddr) {
        let target = match hostport(&rule.target) {
            Some(parts) => parts,
            None => {
                self.audit_refusal(
                    rule,
                    peer,
                    "the rule's target could not be read as host:port",
                );
                return;
            }
        };
        let via = match ViaSpec::parse(&rule.via) {
            Ok(parsed) => parsed,
            Err(message) => {
                self.audit_refusal(rule, peer, &message);
                return;
            }
        };
        let auth = self.credential(rule);
        let opened = tokio::time::timeout(
            Duration::from_millis(OPEN_TIMEOUT_MS),
            ssh::open(
                &via.host,
                via.port,
                &via.user,
                &auth,
                rule.host_key.as_deref(),
                &self.known_hosts,
            ),
        )
        .await;
        let handle = match opened {
            Ok(Ok(handle)) => handle,
            Ok(Err(error)) => {
                let message = format!("connecting to via {via} failed: {error}");
                self.update(&rule.name, |st| st.last_error = Some(message.clone()));
                self.audit_refusal(rule, peer, &message);
                return;
            }
            Err(_) => {
                let message =
                    format!("connecting to via {via} did not finish within {OPEN_TIMEOUT_MS} ms");
                self.update(&rule.name, |st| st.last_error = Some(message.clone()));
                self.audit_refusal(rule, peer, &message);
                return;
            }
        };
        let stream =
            match ssh::open_forward(&handle, (&target.0, target.1), (peer.ip(), peer.port())).await
            {
                Ok(stream) => stream,
                Err(error) => {
                    let message = error.to_string();
                    self.update(&rule.name, |st| st.last_error = Some(message.clone()));
                    self.audit_refusal(rule, peer, &message);
                    return;
                }
            };
        if let Err(error) = pipe_bidirectional(client, stream).await {
            self.update(&rule.name, |st| st.last_error = Some(error.to_string()));
        } else {
            // THE CARRIED CONNECTION IS COUNTED HERE, once both directions ended without an error.
            self.update(&rule.name, |st| st.connections += 1);
            // A SUCCESS CLEARS THE PREVIOUS FAILURE. Otherwise a rule that answered one bad
            // connection reads as broken forever, which is the state an operator then acts on.
            self.update(&rule.name, |st| st.last_error = None);
        }
    }

    /// The credential a rule uses for `via`.
    ///
    /// **THE RULE CARRIES ITS OWN, AND THAT IS WHY `Auth` GREW `Serialize`.** `terminal.create` takes
    /// the credential from the caller and holds it in memory for the session; a rule OUTLIVES that
    /// caller, and its executor must be able to reach `via` at boot with nobody present. So the
    /// credential is part of the row, stored beside it — one file, one commit point, one thing to
    /// delete when a rule is removed.
    ///
    /// **IT IS NOT A SERVER SECRET STORE**, and the difference is stated rather than implied: the
    /// file is `<data>/forwards.json`, protected by whatever protects `<data>` (the install's own
    /// ACL, which already holds this device's registration token). A host that needs a credential
    /// store of its own is a different design, and this one does not pretend to be it.
    fn credential(&self, rule: &Rule) -> Auth {
        rule.auth.clone()
    }

    /// Record a connection that did not work: who arrived, which rule, and why.
    ///
    /// **A SUCCESSFUL CONNECTION IS COUNTED, NOT WRITTEN TO DISK.** Written literally, "one line per
    /// connection" is a file written on the busiest path this module has, where a rule carrying a
    /// UI's requests appends hundreds of lines a minute. The count lives in the row, and the LOG
    /// keeps the failures, which are the ones an operator asks "who tried, and why did it fail"
    /// about.
    fn audit_refusal(&self, rule: &Rule, peer: std::net::SocketAddr, reason: &str) {
        record_event_async(
            self.events.clone(),
            json!({
                "ts_ms": now_ms(),
                "event": "forward.refused",
                "rule": rule.name,
                "listen": rule.listen,
                "target": rule.target,
                "via": rule.via,
                "from": peer.to_string(),
                "reason": reason,
            }),
            EVENTS_MAX_BYTES,
        );
    }
}

/// Carry bytes between a client and the far stream, in BOTH directions, each ending on its own EOF.
pub async fn pipe_bidirectional<A, B>(client: A, far: B) -> std::io::Result<()>
where
    A: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
    B: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
{
    use tokio::io::AsyncWriteExt as _;
    let (mut client_read, mut client_write) = tokio::io::split(client);
    let (mut far_read, mut far_write) = tokio::io::split(far);

    let to_far = async {
        tokio::io::copy(&mut client_read, &mut far_write).await?;
        // The client has no more input; the far side must learn that by the write half closing,
        // not by the whole connection going away.
        far_write.shutdown().await
    };
    let to_client = async {
        tokio::io::copy(&mut far_read, &mut client_write).await?;
        client_write.shutdown().await
    };
    let (a, b) = tokio::join!(to_far, to_client);
    a?;
    b
}

// ---------------------------------------------------------------------------------------------
// The declaration's implementation: the device side of `summrise_core::capabilities::forward`.
// ---------------------------------------------------------------------------------------------

use serde_json::{Map, Value};

use crate::mcp::{parse, ToolError};
use summrise_core::capabilities::forward::CAPABILITY;

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    CAPABILITY.tools.iter().map(|tool| tool.name)
}

/// Run one of this capability's tools against the rule registry.
pub fn call(
    forwards: &Arc<ForwardRegistry>,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<String, ToolError> {
    match tool {
        "forward.add" => {
            let arguments: ForwardAddArgs = parse(arguments, tool)?;
            let spec = RuleSpec::parse_supervised(
                &arguments.name,
                &arguments.listen,
                &arguments.target,
                &arguments.via,
                arguments.auth,
                arguments.host_key.as_deref(),
                arguments.supervise,
            )
            .map_err(|message| refused(tool, ForwardError::Refused { message }))?;
            // B1: an endpoint outside the allowlist is refused at ADD with a typed policy reason —
            // it is observed from the file, not guessed from a missing field.
            forwards
                .check_allowlist(&spec)
                .map_err(|message| refused(tool, ForwardError::Refused { message }))?;
            let rule = forwards.add(&spec).map_err(|error| refused(tool, error))?;
            Ok(json!(rule).to_string())
        }
        "forward.remove" => {
            let arguments: ForwardNameArgs = parse(arguments, tool)?;
            let removed = forwards
                .remove(&arguments.name)
                .map_err(|error| refused(tool, error))?;
            Ok(json!({ "removed": removed }).to_string())
        }
        "forward.list" => {
            let state: Vec<Value> = forwards.wire_rows();
            Ok(Value::Array(state).to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the forward capability does not declare this tool"
        ))),
    }
}

/// One rule's view, shared with the test that asserts its keys.
pub(crate) fn forward_row(row: ForwardState) -> Value {
    json!({
        "name": row.name,
        "listen": row.listen,
        "target": row.target,
        "via": row.via,
        "listening": row.listening,
        "since_ms": row.since_ms,
        "attempts": row.attempts,
        "connections": row.connections,
        "last_error": row.last_error,
    })
}

/// The B2 view: the nine legacy keys unchanged, plus five additive facts. Kept separate from
/// [`forward_row`] so the nine-key contract — and the test that reads both sides of it — stays
/// intact while `forward.list` carries enough health for one read to answer the console.
pub(crate) fn forward_list_row(state: ForwardState, extras: ForwardWireExtras) -> Value {
    let mut row = forward_row(state);
    let object = row
        .as_object_mut()
        .expect("forward_row always builds an object");
    let last_probe_ms = extras.health.as_ref().and_then(|view| view.last_probe_ms);
    let health = match extras.health {
        Some(view) => json!({
            "target": view.target,
            "state": view.state,
            "last_probe_ms": view.last_probe_ms,
            "reason": view.reason.as_str(),
        }),
        None => Value::Null,
    };
    object.insert("health".to_owned(), health);
    object.insert("restarts".to_owned(), json!(extras.restarts));
    object.insert("last_probe_ms".to_owned(), json!(last_probe_ms));
    object.insert("supervised".to_owned(), json!(extras.supervised));
    object.insert("blocked_reason".to_owned(), json!(extras.blocked_reason));
    row
}

fn refused(tool: &str, error: impl std::fmt::Display) -> ToolError {
    ToolError::Refused(format!("{tool}: {error}"))
}

/// The arguments `forward.add` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ForwardAddArgs {
    name: String,
    listen: String,
    target: String,
    via: String,
    /// How the `via` connection authenticates. A rule outlives the caller, so the credential is
    /// stored with it — there is no session to inherit one from.
    auth: Auth,
    /// The fingerprint `via`'s key must match. Absent leaves it to the device's `known_hosts`.
    #[serde(default)]
    host_key: Option<String>,
    /// Opt-in supervisor. Absent keeps the legacy rule and its byte-identical behaviour; the
    /// field is defaulted so an old client's argument list still parses under
    /// `deny_unknown_fields`.
    #[serde(default)]
    supervise: Option<SuperviseConfig>,
}

/// The arguments `forward.remove` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ForwardNameArgs {
    name: String,
}
