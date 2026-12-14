//! The rule table: listing the configured rules and their live state, the wire
//! rows, and the add/remove/reconcile mutations with their persistence.
//!
//! Extracted from `forward.rs` (the first `ForwardRegistry` impl); the methods
//! stay inherent on the registry, so call sites keep the same names and behavior.

use super::*;

impl ForwardRegistry {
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
