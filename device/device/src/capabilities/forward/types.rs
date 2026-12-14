//! Forward rule types: the persisted rule and health rows, the supervision
//! configuration with its validation, and the `host:port` parsing they share.
//!
//! Extracted from `forward.rs`; the parent re-exports the public names, so every
//! existing `forward::<Name>` path and its behaviour are unchanged.

use super::*;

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
            Some("http") => crate::capabilities::monitor::HTTP_TIMEOUT_MS,
            _ => crate::capabilities::monitor::TCP_TIMEOUT_MS,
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
                crate::capabilities::monitor::HTTP_TIMEOUT_MS
            } else {
                crate::capabilities::monitor::TCP_TIMEOUT_MS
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
pub(super) fn backoff_delay(config: &SuperviseConfig, restarts: u64) -> Duration {
    let last = config.backoff_ms.len().saturating_sub(1);
    let index = (restarts as usize).min(last);
    Duration::from_millis(config.backoff_ms.get(index).copied().unwrap_or(0))
}

/// Whether one more restart may be spent. The budget is inclusive: `max_restarts` restarts are
/// allowed, and the next failure leaves the row `failed` instead of looping.
pub(super) fn restart_allowed(config: &SuperviseConfig, restarts_after: u64) -> bool {
    restarts_after <= u64::from(config.max_restarts)
}

/// A rule that has been through [`RuleSpec::parse`]: the executor's inputs must come from something
/// that has been checked, not from whatever a file happened to contain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleSpec {
    pub(super) name: String,
    pub(super) listen: (String, u16),
    pub(super) target: (String, u16),
    pub(super) via: ViaSpec,
    pub(super) auth: Auth,
    pub(super) host_key: Option<String>,
    pub(super) supervise: Option<SuperviseConfig>,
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
#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn password() -> Auth {
        Auth::Password {
            password: "unused-by-these-tests".to_owned(),
        }
    }
    pub(crate) fn spec(name: &str, listen: &str, target: &str, via: &str) -> RuleSpec {
        RuleSpec::parse(name, listen, target, via, password(), None).expect("a valid rule")
    }
    pub(crate) fn supervise(kind: &str) -> SuperviseConfig {
        let mut config = SuperviseConfig::default();
        config.health.kind = Some(kind.to_owned());
        config
    }
    pub(crate) fn key_auth() -> Auth {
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
}
