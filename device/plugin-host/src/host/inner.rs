//! The supervisor's internals: the state machine, the entries it keeps, and the helpers
//! the host's public API drives.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use summrise_core::plugins::tool_name;

use super::registry::{persist, PluginRecord};
use super::{
    ChildProcess, LaunchSpec, Launcher, Options, PluginError, PluginState, PluginStatus,
    PluginToolView,
};
use crate::broker::{AuditSink, BrokerAudit, BrokerHandle, BrokerServer, CallTokenRegistry};
use crate::logs::LogSink;
use crate::session::{PluginTool, Session, SessionError};
use crate::ssh_exec::RusshSshExecutor;
use crate::ssh_profiles::SshProfileStore;

/// The owner-only SSH profile store under the device data directory.
const SSH_PROFILES_FILE: &str = "ssh-profiles.json";

/// Everything the host shares with its supervisor tasks.
pub(super) struct Inner {
    pub(super) data_dir: PathBuf,
    pub(super) options: Options,
    pub(super) launcher: Arc<dyn Launcher>,
    pub(super) state: Mutex<HostState>,
    pub(super) wake: Arc<tokio::sync::Notify>,
    pub(super) stopping: Arc<AtomicBool>,
    pub(super) supervisor: Mutex<Option<tokio::task::JoinHandle<()>>>,
    pub(super) start_tasks: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    #[cfg(test)]
    pub(super) executor_override: Mutex<Option<Arc<dyn crate::ssh_exec::SshExecutor>>>,
    /// The same bus as the host's. The supervisor task holds only a `Weak<Inner>`, so it cannot
    /// reach the `PluginHost` handle; [`super::PluginHost::attach_bus`] sets both and the first attach wins.
    pub(super) bus: OnceLock<Arc<summrise_bus::Bus>>,
}

impl Inner {
    pub(super) fn state(&self) -> MutexGuard<'_, HostState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn abort_start(&self, namespace: &str) {
        if let Some(task) = self
            .start_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(namespace)
        {
            task.abort();
        }
    }

    pub(super) fn abort_all_starts(&self) {
        let mut tasks = self
            .start_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (_, task) in tasks.drain() {
            task.abort();
        }
    }

    fn attempt_is_current(&self, namespace: &str, generation: u64) -> bool {
        if self.stopping.load(Ordering::Acquire) {
            return false;
        }
        self.state().plugins.get(namespace).is_some_and(|entry| {
            entry.generation == generation && matches!(entry.phase, Phase::Starting { .. })
        })
    }

    /// Publish one lifecycle event when a bus is attached. The journal's failure is not the
    /// plugin's failure: the transition already happened.
    fn publish(&self, kind: &str, payload: Value) {
        if let Some(bus) = self.bus.get() {
            let _ = bus.publish(kind, payload);
        }
    }

    /// Spawn the one supervisor task, if it is not running.
    pub(super) fn ensure_supervisor(self: &Arc<Self>) {
        let mut slot = self
            .supervisor
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_some() {
            return;
        }
        let weak = Arc::downgrade(self);
        let wake = Arc::clone(&self.wake);
        let stopping = Arc::clone(&self.stopping);
        let tick = self.options.tick;
        *slot = Some(tokio::spawn(async move {
            loop {
                if stopping.load(Ordering::Acquire) {
                    return;
                }
                tokio::select! {
                    _ = wake.notified() => {}
                    _ = tokio::time::sleep(tick) => {}
                }
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                if stopping.load(Ordering::Acquire) {
                    return;
                }
                inner.tick().await;
                // Do not hold the host across the wait: dropping it is what ends the loop.
                drop(inner);
            }
        }));
    }

    /// One supervision pass: notice a dead session, ping what is due, start what is due.
    async fn tick(self: &Arc<Self>) {
        if self.stopping.load(Ordering::Acquire) {
            return;
        }
        let now = Instant::now();
        let mut crashed = Vec::new();
        let mut pings = Vec::new();
        let mut starts = Vec::new();
        {
            let mut state = self.state();
            for (namespace, entry) in state.plugins.iter_mut() {
                let action = match &entry.phase {
                    Phase::Running { next_ping } => {
                        let alive = entry
                            .live
                            .as_ref()
                            .is_some_and(|live| !live.session.is_closed());
                        if !alive {
                            Some(TickAction::Crashed)
                        } else if now >= *next_ping {
                            let session = entry
                                .live
                                .as_ref()
                                .map(|live| Arc::clone(&live.session))
                                .expect("alive implies a live session");
                            Some(TickAction::Ping(session))
                        } else {
                            None
                        }
                    }
                    // A start attempt that never finished (the task died) is a failure, not a state
                    // to sit in until the process restarts.
                    Phase::Starting { since }
                        if now.saturating_duration_since(*since)
                            > self.options.startup_timeout + self.options.startup_timeout =>
                    {
                        Some(TickAction::Crashed)
                    }
                    Phase::Failed {
                        retry_at: Some(at),
                        permanent: false,
                    } if now >= *at => {
                        starts.push(namespace.clone());
                        None
                    }
                    Phase::Stopped => {
                        starts.push(namespace.clone());
                        None
                    }
                    _ => None,
                };
                match action {
                    Some(TickAction::Crashed) => crashed.push(namespace.clone()),
                    Some(TickAction::Ping(session)) => {
                        entry.phase = Phase::Running {
                            next_ping: now + self.options.ping_interval,
                        };
                        pings.push((namespace.clone(), session));
                    }
                    None => {}
                }
            }
        }

        for namespace in crashed {
            self.fail_restart(&namespace, "the plugin process exited")
                .await;
        }
        for (namespace, session) in pings {
            let inner = Arc::clone(self);
            tokio::spawn(async move {
                let result = session.ping(inner.options.ping_timeout).await;
                inner.ping_result(&namespace, result).await;
            });
        }
        for namespace in starts {
            let inner = Arc::clone(self);
            let task_namespace = namespace.clone();
            let task = tokio::spawn(async move {
                let _ = inner.attempt_start(&namespace, false).await;
            });
            self.start_tasks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(task_namespace, task);
        }
    }

    /// Apply one ping's outcome: a success resets the miss count; three misses restart the plugin.
    async fn ping_result(self: &Arc<Self>, namespace: &str, result: Result<(), SessionError>) {
        match result {
            Ok(()) => {
                let mut state = self.state();
                if let Some(entry) = state.plugins.get_mut(namespace) {
                    if matches!(entry.phase, Phase::Running { .. }) {
                        entry.phase = Phase::Running {
                            next_ping: Instant::now() + self.options.ping_interval,
                        };
                        entry.misses = 0;
                    }
                }
            }
            Err(error) => {
                let restart = {
                    let mut state = self.state();
                    let Some(entry) = state.plugins.get_mut(namespace) else {
                        return;
                    };
                    if !matches!(entry.phase, Phase::Running { .. }) {
                        return;
                    }
                    entry.misses = entry.misses.saturating_add(1);
                    let misses = entry.misses;
                    entry
                        .log
                        .line(format!("summrise: ping {misses}/3 failed: {error}"));
                    misses >= 3
                };
                if restart {
                    self.fail_restart(namespace, "stopped answering pings")
                        .await;
                }
            }
        }
    }

    /// Start the per-plugin capability broker for one `ssh.exec` plugin.
    async fn start_broker(
        &self,
        record: &PluginRecord,
        log: LogSink,
    ) -> Result<Arc<BrokerRuntime>, PluginError> {
        let namespace = &record.manifest.namespace;
        let profiles = Arc::new(
            SshProfileStore::load(&ssh_profiles_path(&self.data_dir)).map_err(|_| {
                PluginError::Failed {
                    namespace: namespace.clone(),
                    detail: "the SSH profile store is missing or invalid".to_owned(),
                }
            })?,
        );
        let endpoint = prepare_broker_endpoint(&self.data_dir, namespace).map_err(|error| {
            PluginError::Failed {
                namespace: namespace.clone(),
                detail: format!("the capability broker endpoint was refused: {error}"),
            }
        })?;
        let registry = Arc::new(CallTokenRegistry::default());
        let token = crate::broker::new_broker_token();
        let audit = Arc::new(HostBrokerAudit {
            log,
            bus: self.bus.get().cloned(),
        });
        #[cfg(test)]
        let executor: Arc<dyn crate::ssh_exec::SshExecutor> = self
            .executor_override
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .unwrap_or_else(|| Arc::new(RusshSshExecutor));
        #[cfg(not(test))]
        let executor = Arc::new(RusshSshExecutor);
        let handle = BrokerServer::bind_with_audit(
            endpoint,
            record.manifest.id.clone(),
            token.clone(),
            Arc::clone(&registry),
            profiles,
            executor,
            Some(audit),
        )
        .await
        .map_err(|error| PluginError::Failed {
            namespace: namespace.clone(),
            detail: error.to_string(),
        })?;
        Ok(Arc::new(BrokerRuntime {
            handle,
            registry,
            token,
        }))
    }

    /// One start attempt: spawn, handshake, catalogue, collision check, then Running.
    ///
    /// `manual` is the operator's restart: it ignores the start budget and the pending backoff, so a
    /// plugin that failed out stays startable. Failures after the spawn return `Ok(failed status)`
    /// (the caller can show the sentence); a collision is `Err`, because there is nothing the plugin
    /// can be allowed to advertise.
    pub(super) async fn attempt_start(
        self: &Arc<Self>,
        namespace: &str,
        manual: bool,
    ) -> Result<PluginStatus, PluginError> {
        let now = Instant::now();
        let (record, log, previous, generation) = {
            let mut state = self.state();
            let Some(entry) = state.plugins.get_mut(namespace) else {
                return Err(PluginError::NotFound {
                    namespace: namespace.to_owned(),
                });
            };
            if self.stopping.load(Ordering::Acquire) {
                return Ok(status_of(entry));
            }
            if manual {
                entry.starts.clear();
                entry.failures = 0;
                entry.last_error = None;
            }
            match &entry.phase {
                Phase::Running { .. } | Phase::Starting { .. } => return Ok(status_of(entry)),
                Phase::Failed {
                    retry_at,
                    permanent,
                } => {
                    if !manual && (*permanent || retry_at.is_some_and(|retry_at| now < retry_at)) {
                        return Ok(status_of(entry));
                    }
                }
                Phase::Stopped => {}
            }
            entry.starts.retain(|started| {
                now.saturating_duration_since(*started) <= self.options.start_window
            });
            if entry.starts.len() >= self.options.max_starts {
                let reason = format!(
                    "failed {} times in {} s; fix the failure, then restart it",
                    entry.starts.len(),
                    self.options.start_window.as_secs()
                );
                entry.phase = Phase::Failed {
                    retry_at: None,
                    permanent: true,
                };
                entry.last_error = Some(reason.clone());
                entry.log.line(format!(
                    "summrise: plugin {namespace} failed too often; not restarting until a manual restart"
                ));
                // The state lock is released right after this return; the publish is the same
                // transition, and the bus is not touched from the child's I/O loop.
                self.publish(
                    "plugin.failed",
                    json!({
                        "id": &entry.record.manifest.id,
                        "namespace": namespace,
                        "reason": reason,
                    }),
                );
                return Ok(status_of(entry));
            }
            entry.starts.push_back(now);
            entry.phase = Phase::Starting { since: now };
            entry.generation = entry.generation.wrapping_add(1);
            let generation = entry.generation;
            entry.tools.clear();
            entry.last_error = None;
            entry.misses = 0;
            let previous = entry.live.take();
            (
                entry.record.clone(),
                entry.log.clone(),
                previous,
                generation,
            )
        };
        if let Some(previous) = previous {
            stop_live(previous, self.options.stop_grace).await;
        }
        if !self.attempt_is_current(namespace, generation) {
            return self.status_or_not_found(namespace);
        }
        self.publish(
            "plugin.starting",
            json!({ "id": &record.manifest.id, "namespace": namespace }),
        );

        let broker = if record
            .manifest
            .capabilities
            .iter()
            .any(|capability| capability == "ssh.exec")
        {
            match self.start_broker(&record, log.clone()).await {
                Ok(broker) => Some(broker),
                Err(error) => {
                    self.record_failure(namespace, generation, error).await;
                    return self.status_or_not_found(namespace);
                }
            }
        } else {
            None
        };
        if !self.attempt_is_current(namespace, generation) {
            if let Some(broker) = &broker {
                broker.stop();
            }
            return self.status_or_not_found(namespace);
        }
        if let Some(broker) = &broker {
            let mut state = self.state();
            if let Some(entry) = state.plugins.get_mut(namespace) {
                entry.starting_broker = Some(Arc::clone(broker));
            }
        }
        let spec = LaunchSpec {
            command: record.manifest.command.clone(),
            cwd: resolve_cwd(&record.path, record.manifest.cwd.as_deref()),
            env: record.manifest.env.clone(),
            broker_endpoint: broker
                .as_ref()
                .map(|broker| broker.handle.endpoint().to_owned()),
            broker_token: broker.as_ref().map(|broker| broker.token.clone()),
            plugin_id: broker.as_ref().map(|_| record.manifest.id.clone()),
            capabilities: record.manifest.capabilities.clone(),
            log: log.clone(),
        };
        let launched = match self.launcher.launch(&spec) {
            Ok(launched) => launched,
            Err(detail) => {
                self.record_failure(
                    namespace,
                    generation,
                    PluginError::Spawn {
                        namespace: namespace.to_owned(),
                        detail,
                    },
                )
                .await;
                return self.status_or_not_found(namespace);
            }
        };
        let session = Arc::new(launched.session);

        let version = match session.initialize(self.options.startup_timeout).await {
            Ok(version) => version,
            Err(error) => {
                launched.child.kill();
                self.record_failure(
                    namespace,
                    generation,
                    PluginError::Failed {
                        namespace: namespace.to_owned(),
                        detail: format!("the handshake failed: {error}"),
                    },
                )
                .await;
                return self.status_or_not_found(namespace);
            }
        };
        if !self.attempt_is_current(namespace, generation) {
            launched.child.kill();
            if let Some(broker) = &broker {
                broker.stop();
            }
            return self.status_or_not_found(namespace);
        }
        log.line(format!(
            "summrise: plugin {namespace} negotiated MCP protocol {version}"
        ));
        let tools = match session.list_tools(self.options.startup_timeout).await {
            Ok(tools) => tools,
            Err(error) => {
                launched.child.kill();
                self.record_failure(
                    namespace,
                    generation,
                    PluginError::Failed {
                        namespace: namespace.to_owned(),
                        detail: format!("tools/list failed: {error}"),
                    },
                )
                .await;
                return self.status_or_not_found(namespace);
            }
        };
        if !self.attempt_is_current(namespace, generation) {
            launched.child.kill();
            if let Some(broker) = &broker {
                broker.stop();
            }
            return self.status_or_not_found(namespace);
        }

        // Namespaced names are the device's contract: an illegal one fails the plugin with the
        // offending name, and a duplicate inside one plugin is the same kind of malformed catalogue.
        let mut names = BTreeSet::new();
        for tool in &tools {
            let full = match tool_name(namespace, &tool.name) {
                Ok(full) => full,
                Err(error) => {
                    launched.child.kill();
                    self.record_failure(
                        namespace,
                        generation,
                        PluginError::InvalidToolName {
                            namespace: namespace.to_owned(),
                            tool: tool.name.clone(),
                            detail: error.to_string(),
                        },
                    )
                    .await;
                    return self.status_or_not_found(namespace);
                }
            };
            if !names.insert(full.clone()) {
                launched.child.kill();
                self.record_failure(
                    namespace,
                    generation,
                    PluginError::InvalidToolName {
                        namespace: namespace.to_owned(),
                        tool: tool.name.clone(),
                        detail: format!("the tool {full} is advertised twice"),
                    },
                )
                .await;
                return self.status_or_not_found(namespace);
            }
        }

        // A built-in name can only collide when the namespace itself does; the reserved-namespace
        // rule catches that at add time. This is the second lock on the same door, because a
        // hand-edited registry must fail rather than shadow `files.read`.
        if let Some(owner) = names.iter().find_map(|name| {
            summrise_core::registry::tool(name).map(|_| "the built-in capabilities")
        }) {
            launched.child.kill();
            let tool = names
                .iter()
                .find(|name| summrise_core::registry::tool(name).is_some())
                .cloned()
                .unwrap_or_default();
            let error = PluginError::ToolCollision {
                tool,
                owner: owner.to_owned(),
            };
            self.record_failure(namespace, generation, error.clone())
                .await;
            return Err(error);
        }

        let tools: Vec<PluginTool> = {
            let mut tools = tools;
            tools.sort_by(|left, right| left.name.cmp(&right.name));
            tools
        };

        // Commit under one borrow, then await nothing while the guard is alive: a `std::sync` guard
        // held across an await would make every `tokio::spawn` of `attempt_start` non-Send.
        let mut post = PostStart::Running;
        let mut live_session = None;
        {
            let mut state = self.state();
            let current = state.plugins.get(namespace).is_some_and(|entry| {
                entry.generation == generation && matches!(entry.phase, Phase::Starting { .. })
            });
            if !current {
                post = PostStart::Stale;
            } else {
                // Another plugin's record may have started while this handshake ran. Namespaces are
                // unique, but a tool carrying the other namespace's prefix is not impossible (`a`
                // exposing `b.c` produces `a.b.c`), so check rather than assume.
                let collision = {
                    let mut taken: BTreeMap<String, String> = BTreeMap::new();
                    for (other_namespace, other) in state.plugins.iter() {
                        if other_namespace == namespace || !other.is_running() {
                            continue;
                        }
                        for candidate in &other.tools {
                            if let Some(full) = advertised_name(other, candidate) {
                                taken.insert(full, other_namespace.clone());
                            }
                        }
                    }
                    names
                        .iter()
                        .find_map(|full| taken.get(full).map(|owner| (full.clone(), owner.clone())))
                };
                if let Some((tool, other_namespace)) = collision {
                    post = PostStart::Collision(PluginError::ToolCollision {
                        tool,
                        owner: format!("plugin {other_namespace}"),
                    });
                } else {
                    let entry = state
                        .plugins
                        .get_mut(namespace)
                        .expect("the entry was checked under the same lock");
                    if self.stopping.load(Ordering::Acquire) {
                        entry.phase = Phase::Stopped;
                        post = PostStart::Stopped;
                    } else {
                        let pid = launched.pid;
                        live_session = Some(Arc::clone(&session));
                        entry.tools = tools;
                        entry.live = Some(Live {
                            session: Arc::clone(&session),
                            child: Arc::clone(&launched.child),
                            broker: broker.clone(),
                        });
                        entry.starting_broker = None;
                        entry.phase = Phase::Running {
                            next_ping: Instant::now() + self.options.ping_interval,
                        };
                        entry.failures = 0;
                        entry.misses = 0;
                        entry.last_error = None;
                        entry.log.line(format!(
                            "summrise: plugin {namespace} started (pid {pid:?}) with {} tool(s)",
                            entry.tools.len()
                        ));
                    }
                }
            }
        }
        let _ = live_session;
        if !matches!(post, PostStart::Running) {
            if let Some(broker) = &broker {
                broker.stop();
            }
            if !matches!(post, PostStart::Stale) && self.attempt_is_current(namespace, generation) {
                let mut state = self.state();
                if let Some(entry) = state.plugins.get_mut(namespace) {
                    entry.starting_broker = None;
                }
            }
        }

        match post {
            PostStart::Running => {
                self.publish(
                    "plugin.ready",
                    json!({ "id": &record.manifest.id, "namespace": namespace }),
                );
                self.status_or_not_found(namespace)
            }
            PostStart::Stopped => {
                launched.child.kill();
                self.publish(
                    "plugin.stopped",
                    json!({ "id": &record.manifest.id, "namespace": namespace }),
                );
                self.status_or_not_found(namespace)
            }
            PostStart::Collision(error) => {
                launched.child.kill();
                self.record_failure(namespace, generation, error.clone())
                    .await;
                Err(error)
            }
            PostStart::Stale => {
                launched.child.kill();
                self.status_or_not_found(namespace)
            }
        }
    }

    /// Put a plugin into `Failed` with a backoff (or permanently, when the budget is spent).
    async fn record_failure(&self, namespace: &str, generation: u64, error: PluginError) {
        if !self.attempt_is_current(namespace, generation) {
            return;
        }
        let reason = error.to_string();
        let (live, starting_broker, id) = {
            let mut state = self.state();
            let Some(entry) = state.plugins.get_mut(namespace) else {
                return;
            };
            let live = entry.live.take();
            let starting_broker = entry.starting_broker.take();
            entry.generation = entry.generation.wrapping_add(1);
            entry.tools.clear();
            entry.failures = entry.failures.saturating_add(1);
            entry.last_error = Some(reason.clone());
            entry
                .log
                .line(format!("summrise: plugin {namespace} failed: {reason}"));

            let now = Instant::now();
            entry.starts.retain(|started| {
                now.saturating_duration_since(*started) <= self.options.start_window
            });
            let permanent = entry.starts.len() >= self.options.max_starts;
            let delay = self.backoff(entry.failures);
            entry.phase = Phase::Failed {
                retry_at: if permanent { None } else { Some(now + delay) },
                permanent,
            };
            entry.log.line(if permanent {
                format!(
                    "summrise: plugin {namespace} failed {} times in {} s; not restarting until a manual restart",
                    entry.starts.len(),
                    self.options.start_window.as_secs()
                )
            } else {
                format!(
                    "summrise: plugin {namespace} restarting in {} ms",
                    delay.as_millis()
                )
            });
            (live, starting_broker, entry.record.manifest.id.clone())
        };
        if let Some(broker) = starting_broker {
            broker.stop();
        }
        if let Some(live) = live {
            stop_live(live, Duration::ZERO).await;
        }
        self.publish(
            "plugin.failed",
            json!({ "id": id, "namespace": namespace, "reason": reason }),
        );
    }

    /// A running plugin died or stopped answering: take it out of `Running` now, schedule the retry.
    pub(super) async fn fail_restart(&self, namespace: &str, reason: &str) {
        self.abort_start(namespace);
        let (live, starting_broker, id) = {
            let mut state = self.state();
            let Some(entry) = state.plugins.get_mut(namespace) else {
                return;
            };
            if !matches!(entry.phase, Phase::Running { .. } | Phase::Starting { .. }) {
                return;
            }
            let live = entry.live.take();
            let starting_broker = entry.starting_broker.take();
            entry.generation = entry.generation.wrapping_add(1);
            entry.tools.clear();
            entry.failures = entry.failures.saturating_add(1);
            entry.misses = 0;
            entry.last_error = Some(reason.to_owned());
            entry
                .log
                .line(format!("summrise: plugin {namespace} {reason}"));

            let now = Instant::now();
            entry.starts.retain(|started| {
                now.saturating_duration_since(*started) <= self.options.start_window
            });
            let permanent = entry.starts.len() >= self.options.max_starts;
            let delay = self.backoff(entry.failures);
            entry.phase = Phase::Failed {
                retry_at: if permanent { None } else { Some(now + delay) },
                permanent,
            };
            entry.log.line(if permanent {
                format!(
                    "summrise: plugin {namespace} failed {} times in {} s; not restarting until a manual restart",
                    entry.starts.len(),
                    self.options.start_window.as_secs()
                )
            } else {
                format!(
                    "summrise: plugin {namespace} restarting in {} ms",
                    delay.as_millis()
                )
            });
            (live, starting_broker, entry.record.manifest.id.clone())
        };
        if let Some(broker) = starting_broker {
            broker.stop();
        }
        if let Some(live) = live {
            stop_live(live, Duration::ZERO).await;
        }
        self.publish(
            "plugin.failed",
            json!({ "id": id, "namespace": namespace, "reason": reason }),
        );
    }

    /// The backoff for the `failures`-th consecutive failure: base, 2x, 4x... capped.
    fn backoff(&self, failures: u32) -> Duration {
        let exponent = failures.saturating_sub(1).min(16);
        self.options
            .retry_base
            .saturating_mul(1u32 << exponent)
            .min(self.options.retry_cap)
    }

    fn status_or_not_found(&self, namespace: &str) -> Result<PluginStatus, PluginError> {
        self.state()
            .plugins
            .get(namespace)
            .map(status_of)
            .ok_or_else(|| PluginError::NotFound {
                namespace: namespace.to_owned(),
            })
    }

    /// Remove a record the caller has decided not to keep, stopping anything it started.
    pub(super) async fn discard(&self, namespace: &str) {
        let live = {
            let mut state = self.state();
            state.plugins.remove(namespace).and_then(|mut entry| {
                entry.tools.clear();
                entry.live.take()
            })
        };
        if let Some(live) = live {
            stop_live(live, self.options.stop_grace).await;
        }
    }

    /// Write the current records to `<data>/plugins.json`, sorted by namespace.
    pub(super) fn persist(&self) -> io::Result<()> {
        let records: Vec<PluginRecord> = self
            .state()
            .plugins
            .values()
            .map(|entry| entry.record.clone())
            .collect();
        persist(&self.data_dir, &records)
    }
}

/// How one handshake ended, once the state lock is no longer held.
pub(super) enum PostStart {
    Running,
    Stopped,
    Collision(PluginError),
    Stale,
}

/// What the supervisor decided to do with one entry this tick.
pub(super) enum TickAction {
    /// The session is closed; fail and schedule a restart.
    Crashed,
    /// The ping is due.
    Ping(Arc<Session>),
}

/// The registry's in-memory state.
pub(super) struct HostState {
    pub(super) plugins: BTreeMap<String, Entry>,
}

/// One installed plugin.
pub(super) struct Entry {
    pub(super) record: PluginRecord,
    pub(super) phase: Phase,
    pub(super) tools: Vec<PluginTool>,
    pub(super) live: Option<Live>,
    pub(super) starting_broker: Option<Arc<BrokerRuntime>>,
    pub(super) generation: u64,
    pub(super) last_error: Option<String>,
    /// The start attempts inside the window, oldest first.
    pub(super) starts: VecDeque<Instant>,
    /// Consecutive failures, driving the backoff.
    pub(super) failures: u32,
    /// Consecutive missed pings.
    pub(super) misses: u32,
    /// One call at a time per plugin.
    pub(super) call_lock: Arc<tokio::sync::Mutex<()>>,
    pub(super) log: LogSink,
}

impl Entry {
    pub(super) fn new(record: PluginRecord, log: LogSink) -> Entry {
        Entry {
            record,
            phase: Phase::Stopped,
            tools: Vec::new(),
            live: None,
            starting_broker: None,
            generation: 0,
            last_error: None,
            starts: VecDeque::new(),
            failures: 0,
            misses: 0,
            call_lock: Arc::new(tokio::sync::Mutex::new(())),
            log,
        }
    }

    pub(super) fn is_running(&self) -> bool {
        matches!(self.phase, Phase::Running { .. }) && self.live.is_some()
    }
}

/// The state machine's phase.
pub(super) enum Phase {
    Stopped,
    Starting {
        since: Instant,
    },
    Running {
        next_ping: Instant,
    },
    Failed {
        retry_at: Option<Instant>,
        permanent: bool,
    },
}

pub(super) struct HostBrokerAudit {
    pub(super) log: LogSink,
    pub(super) bus: Option<Arc<summrise_bus::Bus>>,
}

impl AuditSink for HostBrokerAudit {
    fn record(&self, audit: BrokerAudit) {
        let Ok(record) = serde_json::to_value(&audit) else {
            return;
        };
        self.log.line(format!("summrise: broker audit {record}"));
        if let Some(bus) = &self.bus {
            let _ = bus.publish("plugin.broker", record);
        }
    }
}

/// The per-plugin capability broker; dropping it closes the listener.
pub(super) struct BrokerRuntime {
    pub(super) handle: BrokerHandle,
    pub(super) registry: Arc<CallTokenRegistry>,
    pub(super) token: String,
}

impl BrokerRuntime {
    pub(super) fn stop(&self) {
        self.handle.stop();
    }
}

/// The live half of a running plugin.
pub(super) struct Live {
    pub(super) session: Arc<Session>,
    pub(super) child: Arc<dyn ChildProcess>,
    pub(super) broker: Option<Arc<BrokerRuntime>>,
}

pub(super) fn status_of(entry: &Entry) -> PluginStatus {
    let phase = &entry.phase;
    PluginStatus {
        id: entry.record.manifest.id.clone(),
        namespace: entry.record.manifest.namespace.clone(),
        name: entry.record.manifest.name.clone(),
        version: entry.record.manifest.version.clone(),
        description: entry.record.manifest.description.clone(),
        state: state_of(phase),
        tools: if matches!(phase, Phase::Running { .. }) {
            entry.tools.len()
        } else {
            0
        },
        path: entry.record.path.clone(),
        last_error: entry.last_error.clone(),
    }
}

pub(super) fn state_of(phase: &Phase) -> PluginState {
    match phase {
        Phase::Stopped => PluginState::Stopped,
        Phase::Starting { .. } => PluginState::Starting,
        Phase::Running { .. } => PluginState::Running,
        Phase::Failed { .. } => PluginState::Failed,
    }
}

pub(super) fn view_of(entry: &Entry, tool: &PluginTool) -> PluginToolView {
    PluginToolView {
        name: advertised_name(entry, tool).unwrap_or_else(|| {
            // Every stored tool passed `tool_name` before it was stored; this branch exists so the
            // catalogue can never fail to build, and would be a bug rather than a user error.
            format!("{}.{}", entry.record.manifest.namespace, tool.name)
        }),
        title: tool.title.clone(),
        description: tool.description.clone(),
        input_schema: tool.input_schema.clone(),
        read_only: tool.read_only,
        destructive_hint: tool.destructive,
        destructive: tool.destructive(),
        idempotent: tool.idempotent,
        open_world: tool.open_world,
    }
}

/// The advertised name of one stored tool, or `None` if the stored name is somehow illegal.
pub(super) fn advertised_name(entry: &Entry, tool: &PluginTool) -> Option<String> {
    tool_name(&entry.record.manifest.namespace, &tool.name).ok()
}

/// The namespaced names a running plugin contributes; empty for a plugin that is not running.
pub(super) fn registered_tool_names(entry: &Entry) -> BTreeSet<String> {
    if !entry.is_running() {
        return BTreeSet::new();
    }
    entry
        .tools
        .iter()
        .filter_map(|tool| advertised_name(entry, tool))
        .collect()
}

/// Close stdin, wait the grace, then kill whatever is left.
pub(super) async fn stop_live(live: Live, grace: Duration) {
    if let Some(broker) = &live.broker {
        broker.stop();
    }
    live.session.shutdown(grace).await;
    live.child.kill();
}

/// Where a namespace's log lives: `<data>/logs/plugin-<namespace>.log`.
pub(super) fn log_path(data_dir: &Path, namespace: &str) -> PathBuf {
    data_dir
        .join("logs")
        .join(format!("plugin-{namespace}.log"))
}

pub(super) fn ssh_profiles_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SSH_PROFILES_FILE)
}

pub(super) fn prepare_broker_endpoint(data_dir: &Path, namespace: &str) -> io::Result<String> {
    let run = data_dir.join("run");
    fs::create_dir_all(&run)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&run, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    summrise_winsec::protect_dir(&run).map_err(|detail| {
        io::Error::other(format!("the broker directory was refused: {detail}"))
    })?;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;

        // `sun_path` is a hard kernel limit, NUL included: 108 bytes on Linux, 104 on macOS/BSD.
        // A long `data_dir` (a deep home, macOS's long TMPDIR) must not stop a plugin from starting,
        // so the endpoint is budgeted: a short name in `data/run` when it fits, and the temp
        // directory when even that does not. The pid and the nonce keep it unique per process and
        // per broker, which is what the old name's uniqueness rested on too.
        const SUN_PATH_MAX: usize = if cfg!(target_os = "linux") { 107 } else { 103 };
        let pid = std::process::id();
        let candidates = [
            run.join(format!("b-{namespace}-{pid}-{nonce}.sock")),
            run.join(format!("b-{pid}-{nonce}.sock")),
            std::env::temp_dir().join(format!("sm-b-{pid}-{nonce}.sock")),
        ];
        for candidate in candidates {
            if candidate.as_os_str().as_bytes().len() <= SUN_PATH_MAX {
                return Ok(candidate.display().to_string());
            }
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the broker endpoint does not fit in {SUN_PATH_MAX} bytes"),
        ))
    }
    #[cfg(windows)]
    {
        Ok(format!(
            r"\\.\pipe\summrise-plugin-{}-{nonce}",
            std::process::id()
        ))
    }
}

/// The working directory a launch uses: the plugin's own directory unless the manifest says
/// otherwise (validation has already proven the value is relative and cannot climb out).
pub(super) fn resolve_cwd(plugin_dir: &str, cwd: Option<&str>) -> PathBuf {
    let root = Path::new(plugin_dir);
    match cwd {
        Some(cwd) if !cwd.is_empty() => root.join(cwd),
        _ => root.to_path_buf(),
    }
}

/// Whether `command` names something runnable: absolute, relative to the plugin directory, or on
/// `PATH`. The launcher still lets the operating system resolve it; this is the install-time check
/// that refuses a typo before a record exists.
pub(super) fn resolve_executable(plugin_dir: &Path, command: &str) -> Result<(), ()> {
    let candidate = Path::new(command);
    if candidate.is_absolute() {
        return if candidate.is_file() { Ok(()) } else { Err(()) };
    }
    if command.contains('/') || command.contains('\\') {
        return if plugin_dir.join(candidate).is_file() {
            Ok(())
        } else {
            Err(())
        };
    }
    let Some(path) = std::env::var_os("PATH") else {
        return Err(());
    };
    for directory in std::env::split_paths(&path) {
        if directory.join(candidate).is_file() {
            return Ok(());
        }
        #[cfg(windows)]
        for extension in windows_extensions() {
            if directory.join(format!("{command}{extension}")).is_file() {
                return Ok(());
            }
        }
    }
    Err(())
}

#[cfg(windows)]
pub(super) fn windows_extensions() -> Vec<String> {
    std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned())
        .split(';')
        .filter(|extension| !extension.is_empty())
        .map(str::to_lowercase)
        .collect()
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}
