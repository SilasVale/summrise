//! The supervised generation: the in-memory health bookkeeping, the audit row
//! emission and the supervisor loop that probes, restarts and drains one rule.
//!
//! Extracted from `forward.rs` (the first `ForwardRegistry` impl); the methods
//! stay inherent on the registry, so call sites keep the same names and behavior.

use super::*;

impl ForwardRegistry {
    /// One rule's in-memory health view. A legacy rule has no entry and reads as `starting` with
    /// zero restarts — the honest "never observed" answer.
    pub(super) fn supervision(&self, name: &str) -> SupervisionState {
        lock(&self.inner)
            .supervision
            .get(name)
            .cloned()
            .unwrap_or_default()
    }

    pub(super) fn is_blocked(&self, name: &str) -> bool {
        lock(&self.inner).blocked.contains_key(name)
    }

    pub(super) fn update_supervision(&self, name: &str, f: impl FnOnce(&mut SupervisionState)) {
        let mut inner = lock(&self.inner);
        f(inner.supervision.entry(name.to_owned()).or_default());
        // A test watch is told every observed change, so it awaits an exact row instead of
        // polling for one. Production has no watcher and pays nothing for this.
        #[cfg(test)]
        if let Some(watch) = &inner.supervision_watch {
            let _ = watch.send(inner.supervision.clone());
        }
    }

    /// Test-only: a receiver of every supervision-map change, for a test that awaits an exact
    /// state rather than polling a window of wall-clock time.
    #[cfg(test)]
    pub(super) fn watch_supervision(
        &self,
    ) -> tokio::sync::watch::Receiver<HashMap<String, SupervisionState>> {
        let mut inner = lock(&self.inner);
        inner
            .supervision_watch
            .get_or_insert_with(|| tokio::sync::watch::channel(HashMap::new()).0)
            .subscribe()
    }

    /// Emit at most one eight-key audit row for an observed state change. The gate and the
    /// cancellation precedence live in `forward_events`; this method only supplies the observed
    /// facts and writes synchronously — the exit path must not leave a row in a detached task.
    pub(super) fn emit(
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
    pub(super) fn audited(rule: &Rule) -> bool {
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
    pub(super) fn supervisor_generation(&self, name: &str) -> Option<u64> {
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
    pub(super) fn ensure_supervisor(&self, name: &str, stop: &Cancel) -> u64 {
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
    pub(super) async fn run_supervisor(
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
            // A test that supplies its own verdicts is not about the bind at all, so it skips
            // this check instead of racing a real socket for it.
            #[cfg(test)]
            let injected = super::gate::injected_verdict(&rule.listen);
            #[cfg(not(test))]
            let injected = None::<tokio::sync::oneshot::Receiver<ProbeVerdict>>;
            if injected.is_none() && !self.is_listening(&rule.name) {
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
            let (carried, target_verdict) = match injected {
                #[cfg(test)]
                Some(verdict) => {
                    // The injected verdict keeps the probe's cancellation contract: a stopped
                    // supervisor exits instead of waiting for a verdict nobody will send.
                    let supplied = tokio::select! {
                        () = stop.cancelled() => return,
                        verdict = verdict => {
                            verdict.unwrap_or_else(|_| ProbeVerdict::carried(false, false))
                        }
                    };
                    (supplied, None)
                }
                _ => probe_both(&config, &rule, &self.known_hosts, &stop).await,
            };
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
}
