//! The listener lifecycle: constructing the registry from disk, the allowlist seam,
//! and starting/stopping the executors that own the rule listeners.
//!
//! Extracted from `forward.rs` (the first `ForwardRegistry` impl, now empty there);
//! the methods stay inherent on the registry, so call sites keep the same names.

use super::*;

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
    pub(super) fn allowlist(&self) -> Allowlist {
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
                    crate::capabilities::forward_allowlist::ALLOWLIST_FILE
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
    pub(super) fn spawn_executor(self: &Arc<Self>, rule: &Rule, cancel: Cancel, ladder: Vec<u64>) {
        let registry = Arc::clone(self);
        let spawned = rule.clone();
        tokio::spawn(async move {
            registry.run_executor(spawned, cancel, ladder).await;
        });
    }

    pub(super) fn is_listening(&self, name: &str) -> bool {
        lock(&self.inner)
            .states
            .get(name)
            .map(|state| state.listening)
            .unwrap_or(false)
    }
}
