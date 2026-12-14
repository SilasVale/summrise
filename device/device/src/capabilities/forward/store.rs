//! The registry store: the shared `Inner` state, the mutex helper, the rule
//! table's save/load with its load-time validation, the health-row mapping, and
//! the event lines the executors and the supervisor append.
//!
//! Extracted from `forward.rs`; the parent imports every moved name, so the
//! registry, executor, probe, table and listener modules reach them as before.

use super::*;

#[derive(Default)]
pub(super) struct Inner {
    pub(super) rules: Vec<Rule>,
    pub(super) states: HashMap<String, ForwardState>,
    pub(super) cancels: HashMap<String, Cancel>,
    /// One stop token plus generation per supervised rule's probe loop. Kept apart from `cancels`
    /// so an executor rebuild never silently leaves a second prober behind; the generation is
    /// bumped on every insertion/replacement, so a verdict from the previous token is discarded.
    pub(super) supervisors: HashMap<String, SupervisorToken>,
    /// The epoch source: `reconcile` takes the next value whenever it installs a supervisor.
    pub(super) next_generation: u64,
    /// Health verdicts and the spent restart budget; in memory only, one entry per supervised row.
    pub(super) supervision: HashMap<String, SupervisionState>,
    /// The pre-exit hook is composed once per process, not once per `start()`.
    pub(super) supervisor_registered: bool,
    /// Rules whose executor no longer matches their row.
    pub(super) needs_rebuild: HashMap<String, bool>,
    /// Rows that failed validation on load — a hand-edited `forwards.json` is displayed with its
    /// sentence but is never dialed. Unknown future `supervise` fields stay ignored.
    pub(super) blocked: HashMap<String, String>,
    /// Test-only change feed of `supervision`, so a test awaits an exact row instead of polling
    /// for one. Absent in production, where nothing subscribes.
    #[cfg(test)]
    pub(super) supervision_watch:
        Option<tokio::sync::watch::Sender<HashMap<String, SupervisionState>>>,
}

pub(super) fn state_of(rule: &Rule, state: Option<&ForwardState>) -> ForwardState {
    let mut out = state.cloned().unwrap_or_default();
    out.name = rule.name.clone();
    out.listen = rule.listen.clone();
    out.target = rule.target.clone();
    out.via = rule.via.clone();
    out
}

pub(super) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poison| poison.into_inner())
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

/// The audit's four-value health is the wire's health without the capability's type, so the row has
/// no dependency on the state struct. The mapping is total and never guesses.
pub(super) fn health_of(health: ForwardHealth) -> EventHealth {
    match health {
        ForwardHealth::Starting => EventHealth::Starting,
        ForwardHealth::Healthy => EventHealth::Healthy,
        ForwardHealth::Degraded => EventHealth::Degraded,
        ForwardHealth::Failed => EventHealth::Failed,
    }
}

/// Write the table atomically: a sibling first, then a rename.
pub(super) fn save(path: &Path, rules: &[Rule]) -> std::io::Result<()> {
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
pub(super) fn load(path: &Path) -> Vec<Rule> {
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
pub(super) fn effective_health_target<'a>(config: &'a SuperviseConfig, rule: &'a Rule) -> &'a str {
    config.health.target.as_deref().unwrap_or(&rule.target)
}

/// The ONE endpoint policy check, shared by load-time validation and the dial-time recheck.
/// `Some(sentence)` means refused; `None` means all three endpoints are permitted. The same
/// normalization and the same allowlist decide both, so "valid on disk" and "allowed at dial"
/// cannot disagree.
pub(super) fn endpoint_refusal(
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
pub(super) fn validate_loaded(rules: &[Rule], data: &Path) -> HashMap<String, String> {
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
pub(super) fn record_event_async(path: PathBuf, event: serde_json::Value, max_bytes: u64) {
    match tokio::runtime::Handle::try_current() {
        Ok(_) => {
            tokio::task::spawn_blocking(move || record_event(&path, event, max_bytes));
        }
        // No reactor: the write happens here, on this thread, because there is no worker to borrow
        // and dropping the line would be the one failure D6 must not have.
        Err(_) => record_event(&path, event, max_bytes),
    }
}

pub(super) fn record_event(path: &Path, event: serde_json::Value, max_bytes: u64) {
    // B1: the append goes through the ONE process-wide lock. Four writers share this file; a line
    // written outside the lock can interleave with the audit's line into a torn pair. The write is
    // synchronous so the composed pre-exit hook can flush a `stopped` row before `process::exit(0)`.
    let mut line = event.to_string();
    line.push('\n');
    let _ = crate::event_log::append_line(path, &line, Some(max_bytes));
}
