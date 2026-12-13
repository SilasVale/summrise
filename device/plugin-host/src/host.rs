//! The plugin supervisor (design §8.2): the registry of installed plugins, and the state machine that
//! keeps each one alive.
//!
//! A plugin is a directory with a `plugin.json`; installing it *registers the path*. The directory
//! stays the developer's, removal never deletes it, and nothing is copied. The state machine is the
//! spec's diagram made real:
//!
//! ```text
//! add -> validate -> spawn -> initialize -> tools/list -> Running
//!                                     | failure          | ping x 3 failed / crash
//!                                     v                  v
//!                                  Failed <- backoff restart (1s,2s,4s,8s,16s,30s cap)
//!                                     |
//!                                     +-- manual restart
//! remove / shutdown -> close stdin -> grace -> kill
//! ```
//!
//! Every spawn goes through [`Launcher`], a one-method boundary. Production uses [`ProcessLauncher`]
//! (`tokio::process`); the tests replace it with a scripted peer over `tokio::io::duplex`. The
//! protocol is not replaced: both sides construct the real [`Session`], so the state machine is
//! proven against the code production runs.
//!
//! **Nothing here outlives the host.** The supervisor holds a `Weak`, so dropping the last host drops
//! the state — and with it the real child, whose command is built with `kill_on_drop`. [`stop_all`]
//! is the orderly path (close stdin, grace, kill) and is called on the device's shutdown.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use summrise_core::plugins::{tool_name, MANIFEST_FILE};

use super::broker::{AuditSink, BrokerAudit, BrokerHandle, BrokerServer, CallTokenRegistry};
use super::logs::{self, LogSink};
use super::session::{PluginTool, Session, SessionError};
use crate::ssh_exec::RusshSshExecutor;
use crate::ssh_profiles::SshProfileStore;

mod launch;

pub use launch::{ChildProcess, LaunchSpec, Launched, Launcher, ProcessLauncher};

mod error;

pub use error::PluginError;

mod types;

pub use types::{Options, PluginInspection, PluginState, PluginStatus, PluginToolView};

mod registry;

use registry::{persist, PluginRecord};

mod api;

/// The owner-only SSH profile store under the device data directory.
const SSH_PROFILES_FILE: &str = "ssh-profiles.json";

/// The installed plugins and their supervisor.
pub struct PluginHost {
    inner: Arc<Inner>,
    /// The process's event bus, attached once the process has one. A host without it is silent,
    /// which is what tests and standalone callers want.
    bus: OnceLock<Arc<summrise_bus::Bus>>,
}

/// Everything the host shares with its supervisor tasks.
struct Inner {
    data_dir: PathBuf,
    options: Options,
    launcher: Arc<dyn Launcher>,
    state: Mutex<HostState>,
    wake: Arc<tokio::sync::Notify>,
    stopping: Arc<AtomicBool>,
    supervisor: Mutex<Option<tokio::task::JoinHandle<()>>>,
    start_tasks: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    #[cfg(test)]
    executor_override: Mutex<Option<Arc<dyn crate::ssh_exec::SshExecutor>>>,
    /// The same bus as the host's. The supervisor task holds only a `Weak<Inner>`, so it cannot
    /// reach the `PluginHost` handle; [`PluginHost::attach_bus`] sets both and the first attach wins.
    bus: OnceLock<Arc<summrise_bus::Bus>>,
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, HostState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn abort_start(&self, namespace: &str) {
        if let Some(task) = self
            .start_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(namespace)
        {
            task.abort();
        }
    }

    fn abort_all_starts(&self) {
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
    fn ensure_supervisor(self: &Arc<Self>) {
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
        let token = super::broker::new_broker_token();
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
    async fn attempt_start(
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
    async fn fail_restart(&self, namespace: &str, reason: &str) {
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
    async fn discard(&self, namespace: &str) {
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
    fn persist(&self) -> io::Result<()> {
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
enum PostStart {
    Running,
    Stopped,
    Collision(PluginError),
    Stale,
}

/// What the supervisor decided to do with one entry this tick.
enum TickAction {
    /// The session is closed; fail and schedule a restart.
    Crashed,
    /// The ping is due.
    Ping(Arc<Session>),
}

/// The registry's in-memory state.
struct HostState {
    plugins: BTreeMap<String, Entry>,
}

/// One installed plugin.
struct Entry {
    record: PluginRecord,
    phase: Phase,
    tools: Vec<PluginTool>,
    live: Option<Live>,
    starting_broker: Option<Arc<BrokerRuntime>>,
    generation: u64,
    last_error: Option<String>,
    /// The start attempts inside the window, oldest first.
    starts: VecDeque<Instant>,
    /// Consecutive failures, driving the backoff.
    failures: u32,
    /// Consecutive missed pings.
    misses: u32,
    /// One call at a time per plugin.
    call_lock: Arc<tokio::sync::Mutex<()>>,
    log: LogSink,
}

impl Entry {
    fn new(record: PluginRecord, log: LogSink) -> Entry {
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

    fn is_running(&self) -> bool {
        matches!(self.phase, Phase::Running { .. }) && self.live.is_some()
    }
}

/// The state machine's phase.
enum Phase {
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

struct HostBrokerAudit {
    log: LogSink,
    bus: Option<Arc<summrise_bus::Bus>>,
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
struct BrokerRuntime {
    handle: BrokerHandle,
    registry: Arc<CallTokenRegistry>,
    token: String,
}

impl BrokerRuntime {
    fn stop(&self) {
        self.handle.stop();
    }
}

/// The live half of a running plugin.
struct Live {
    session: Arc<Session>,
    child: Arc<dyn ChildProcess>,
    broker: Option<Arc<BrokerRuntime>>,
}

fn status_of(entry: &Entry) -> PluginStatus {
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

fn state_of(phase: &Phase) -> PluginState {
    match phase {
        Phase::Stopped => PluginState::Stopped,
        Phase::Starting { .. } => PluginState::Starting,
        Phase::Running { .. } => PluginState::Running,
        Phase::Failed { .. } => PluginState::Failed,
    }
}

fn view_of(entry: &Entry, tool: &PluginTool) -> PluginToolView {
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
fn advertised_name(entry: &Entry, tool: &PluginTool) -> Option<String> {
    tool_name(&entry.record.manifest.namespace, &tool.name).ok()
}

/// The namespaced names a running plugin contributes; empty for a plugin that is not running.
fn registered_tool_names(entry: &Entry) -> BTreeSet<String> {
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
async fn stop_live(live: Live, grace: Duration) {
    if let Some(broker) = &live.broker {
        broker.stop();
    }
    live.session.shutdown(grace).await;
    live.child.kill();
}

/// Where a namespace's log lives: `<data>/logs/plugin-<namespace>.log`.
fn log_path(data_dir: &Path, namespace: &str) -> PathBuf {
    data_dir
        .join("logs")
        .join(format!("plugin-{namespace}.log"))
}

fn ssh_profiles_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SSH_PROFILES_FILE)
}

fn prepare_broker_endpoint(data_dir: &Path, namespace: &str) -> io::Result<String> {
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
fn resolve_cwd(plugin_dir: &str, cwd: Option<&str>) -> PathBuf {
    let root = Path::new(plugin_dir);
    match cwd {
        Some(cwd) if !cwd.is_empty() => root.join(cwd),
        _ => root.to_path_buf(),
    }
}

/// Whether `command` names something runnable: absolute, relative to the plugin directory, or on
/// `PATH`. The launcher still lets the operating system resolve it; this is the install-time check
/// that refuses a typo before a record exists.
fn resolve_executable(plugin_dir: &Path, command: &str) -> Result<(), ()> {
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
fn windows_extensions() -> Vec<String> {
    std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned())
        .split(';')
        .filter(|extension| !extension.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use serde_json::Value;

    use super::*;
    use crate::test_support::TempDir;
    use crate::test_support::{
        host, options as test_options, plugin_dir, wait_until, ScriptedLauncher,
    };

    /// The longest a test waits for a state change. The supervisor's timings are milliseconds, so
    /// this is only a guard against a real hang, not a budget the machine is expected to use.
    const WAIT: Duration = Duration::from_secs(10);

    struct SuccessExecutor(AtomicUsize);

    #[async_trait::async_trait]
    impl crate::ssh_exec::SshExecutor for SuccessExecutor {
        async fn exec(
            &self,
            _profile: &crate::ssh_profiles::SshProfile,
            _argv: &[String],
            _limits: crate::ssh_exec::ExecLimits,
        ) -> Result<crate::ssh_exec::ExecOutcome, crate::ssh_exec::ExecError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(crate::ssh_exec::ExecOutcome {
                exit_code: Some(0),
                stdout: "ok".to_owned(),
                stderr: String::new(),
                duration_ms: 1,
                stdout_truncated: false,
                stderr_truncated: false,
            })
        }
    }

    async fn is_state(host: &PluginHost, namespace: &str, wanted: PluginState) -> bool {
        host.status(namespace)
            .is_some_and(|status| status.state == wanted)
    }

    /// The registry row a plugin directory would have been given: its manifest, its canonical path.
    fn record_for(source: &Path) -> Value {
        let text =
            fs::read_to_string(source.join(MANIFEST_FILE)).expect("the manifest is readable");
        let manifest: Value = serde_json::from_str(&text).expect("the manifest is JSON");
        json!({
            "manifest": manifest,
            "path": source.display().to_string(),
            "installed_at_ms": 0
        })
    }

    /// Write the registry file by hand, before the host reads it: the hand-edited / older-build case.
    fn write_registry(dir: &TempDir, records: Vec<Value>) {
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        fs::write(
            data.join("plugins.json"),
            json!({ "version": 1, "plugins": records }).to_string(),
        )
        .expect("the registry is written");
    }

    fn host_with(dir: &TempDir, launcher: Arc<ScriptedLauncher>, options: Options) -> PluginHost {
        PluginHost::with_launcher(&dir.join("data"), launcher, options)
    }

    fn ssh_plugin_dir(dir: &TempDir, namespace: &str) -> PathBuf {
        let source = plugin_dir(dir, namespace);
        let path = source.join(MANIFEST_FILE);
        let mut manifest: Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        manifest["capabilities"] = json!(["ssh.exec"]);
        fs::write(path, manifest.to_string()).unwrap();
        source
    }

    fn write_ssh_profiles(dir: &TempDir) {
        let data = dir.join("data");
        fs::create_dir_all(&data).unwrap();
        let command = std::env::current_exe().unwrap().display().to_string();
        let document = json!({
            "version": 1,
            "profiles": [{
                "id": "work-build",
                "host": "10.10.61.83",
                "port": 22122,
                "user": "zhengsaisi",
                "key_path": "/home/operator/.ssh/work-build",
                "host_key": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "grants": [{
                    "plugin_id": "com.example.kiln",
                    "allowed_executables": [command],
                    "read_only_prefixes": [[command, "--json", "projects", "list"]],
                    "destructive_prefixes": [[command, "--json", "build", "start"]]
                }]
            }]
        });
        let path = data.join("ssh-profiles.json");
        fs::write(&path, document.to_string()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        #[cfg(windows)]
        summrise_winsec::protect_file(&path).unwrap();
    }

    fn recorded_broker_host(
        dir: &TempDir,
        launcher: Arc<ScriptedLauncher>,
        options: Options,
    ) -> Arc<PluginHost> {
        write_ssh_profiles(dir);
        let source = ssh_plugin_dir(dir, "kiln");
        write_registry(dir, vec![record_for(&source)]);
        Arc::new(host_with(dir, launcher, options))
    }

    #[tokio::test]
    async fn add_starts_the_plugin_advertises_its_tools_and_routes_a_call() {
        let dir = TempDir::new("plugin-add");
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        let source = plugin_dir(&dir, "hello");

        let (status, tools) = host.add(&source).await.expect("the plugin starts");
        assert_eq!(status.state, PluginState::Running);
        assert_eq!(status.namespace, "hello");
        assert_eq!(status.name, "hello plugin");
        assert_eq!(status.version, "0.1.0");
        assert_eq!(status.tools, 1);
        assert_eq!(tools, 1);
        assert_eq!(status.last_error, None);
        assert_eq!(
            status.path,
            fs::canonicalize(&source).unwrap().display().to_string()
        );

        let listed = host.list().await;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].state, PluginState::Running);
        assert_eq!(listed[0].tools, 1);

        let views = host.tools();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].name, "hello.greet");
        assert_eq!(views[0].title.as_deref(), Some("Greet someone"));
        assert!(!views[0].destructive, "the plugin said it is read-only");
        assert_eq!(host.destructive("hello.greet"), Some(false));
        assert_eq!(host.destructive("hello.unknown"), None);
        assert_eq!(host.destructive("files.read"), None);
        assert!(host.is_running("hello"));
        assert!(!host.is_running("hello2"));

        // The plugin is sent its own tool name, not the namespaced one the device advertises.
        let text = host
            .call("hello.greet", json!({ "name": "Bob" }))
            .await
            .expect("the call reaches the scripted plugin");
        assert_eq!(text, "greet says hi Bob");
        assert_eq!(launcher.launches.load(Ordering::SeqCst), 1);

        let registry = fs::read_to_string(dir.join("data").join("plugins.json"))
            .expect("the registry is written");
        let registry: Value = serde_json::from_str(&registry).expect("the registry is JSON");
        assert_eq!(registry["version"], 1);
        assert_eq!(registry["plugins"][0]["manifest"]["namespace"], "hello");
        assert_eq!(registry["plugins"][0]["path"], status.path);
    }

    #[tokio::test]
    async fn an_ssh_exec_plugin_gets_a_private_broker_and_call_token() {
        let dir = TempDir::new("plugin-broker");
        write_ssh_profiles(&dir);
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        let status = host
            .add(&ssh_plugin_dir(&dir, "kiln"))
            .await
            .expect("the brokered plugin starts")
            .0;
        assert_eq!(status.state, PluginState::Running);

        let spec = launcher.specs().pop().expect("one launch spec");
        assert_eq!(spec.plugin_id.as_deref(), Some("com.example.kiln"));
        assert!(spec
            .capabilities
            .iter()
            .any(|capability| capability == "ssh.exec"));
        let endpoint = spec.broker_endpoint.expect("broker endpoint");
        let broker_token = spec.broker_token.clone().expect("broker token");
        assert!(!broker_token.is_empty());
        #[cfg(unix)]
        assert!(Path::new(&endpoint).exists(), "the broker listener is live");

        host.call("kiln.greet", json!({ "name": "Bob" }))
            .await
            .expect("the brokered tool call answers");
        let calls = launcher.calls.lock().unwrap().clone();
        let token = calls
            .last()
            .expect("one call")
            .pointer("/_meta/summrise_call")
            .and_then(Value::as_str)
            .expect("the host injected a call token");
        assert!(!token.is_empty());

        #[cfg(unix)]
        {
            use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
            use tokio::net::UnixStream;

            let request = json!({
                "kind": "ssh.exec",
                "broker_token": broker_token.clone(),
                "tool_name": "kiln.projects",
                "profile": "work-build",
                "argv": ["super-secret-argv"],
                "timeout_ms": 1000,
                "max_output_bytes": 1024,
                "call_token": "super-secret-call-token"
            });
            let mut stream = UnixStream::connect(&endpoint).await.unwrap();
            stream
                .write_all(format!("{request}\n").as_bytes())
                .await
                .unwrap();
            let mut reader = tokio::io::BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let response: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(response["ok"], false);
            let log = fs::read_to_string(dir.join("data/logs/plugin-kiln.log")).unwrap();
            assert!(log.contains("broker audit"), "{log}");
            assert!(log.contains("com.example.kiln"), "{log}");
            assert!(!log.contains("super-secret"), "{log}");
            assert!(!log.contains(&broker_token), "{log}");
        }

        host.stop_all().await;
        #[cfg(unix)]
        assert!(
            !Path::new(&endpoint).exists(),
            "stop closes and removes the broker"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn host_call_tokens_bind_tool_consent_and_replay() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        use tokio::net::UnixStream;

        async fn call(
            endpoint: &str,
            broker_token: &str,
            tool_name: &str,
            call_token: &str,
            argv: Vec<String>,
        ) -> Value {
            let request = json!({
                "kind": "ssh.exec",
                "broker_token": broker_token,
                "tool_name": tool_name,
                "profile": "work-build",
                "argv": argv,
                "timeout_ms": 1000,
                "max_output_bytes": 1024,
                "call_token": call_token
            });
            let mut stream = UnixStream::connect(endpoint).await.unwrap();
            stream
                .write_all(format!("{request}\n").as_bytes())
                .await
                .unwrap();
            let mut reader = tokio::io::BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            serde_json::from_str(&line).unwrap()
        }

        let dir = TempDir::new("plugin-broker-token-binding");
        write_ssh_profiles(&dir);
        let launcher = ScriptedLauncher::new(vec![
            json!({
                "name": "greet",
                "inputSchema": { "type": "object", "properties": { "name": { "type": "string" } } },
                "annotations": { "readOnlyHint": true, "destructiveHint": false }
            }),
            json!({
                "name": "build",
                "inputSchema": { "type": "object", "properties": { "name": { "type": "string" } } },
                "annotations": { "readOnlyHint": false, "destructiveHint": true }
            }),
        ]);
        let executor = Arc::new(SuccessExecutor(AtomicUsize::new(0)));
        let mut options = test_options();
        options.call_timeout = Duration::from_millis(50);
        let host = host_with(&dir, Arc::clone(&launcher), options);
        *host
            .inner
            .executor_override
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(executor.clone());
        host.add(&ssh_plugin_dir(&dir, "kiln")).await.unwrap();
        let spec = launcher.specs().pop().unwrap();
        let endpoint = spec.broker_endpoint.unwrap();
        let broker_token = spec.broker_token.unwrap();
        for name in ["one", "two", "three"] {
            host.call("kiln.greet", json!({ "name": name }))
                .await
                .unwrap();
        }
        host.call("kiln.build", json!({ "name": "build" }))
            .await
            .unwrap();
        let calls = launcher.calls.lock().unwrap().clone();
        let tokens: Vec<String> = calls
            .iter()
            .map(|call| call["_meta"]["summrise_call"].as_str().unwrap().to_owned())
            .collect();
        let command = std::env::current_exe().unwrap().display().to_string();
        let read = vec![
            command.clone(),
            "--json".to_owned(),
            "projects".to_owned(),
            "list".to_owned(),
        ];
        let destructive = vec![
            command,
            "--json".to_owned(),
            "build".to_owned(),
            "start".to_owned(),
        ];
        assert_eq!(
            call(
                &endpoint,
                &broker_token,
                "kiln.other",
                &tokens[0],
                read.clone()
            )
            .await["ok"],
            false
        );
        assert_eq!(executor.0.load(Ordering::SeqCst), 0);
        assert_eq!(
            call(
                &endpoint,
                &broker_token,
                "kiln.greet",
                &tokens[1],
                read.clone()
            )
            .await["ok"],
            true
        );
        assert_eq!(executor.0.load(Ordering::SeqCst), 1);
        assert_eq!(
            call(
                &endpoint,
                &broker_token,
                "kiln.greet",
                &tokens[1],
                read.clone()
            )
            .await["ok"],
            false
        );
        assert_eq!(
            call(
                &endpoint,
                &broker_token,
                "kiln.greet",
                &tokens[2],
                destructive.clone()
            )
            .await["ok"],
            false
        );
        assert_eq!(executor.0.load(Ordering::SeqCst), 1);
        assert_eq!(
            call(
                &endpoint,
                &broker_token,
                "kiln.build",
                &tokens[3],
                destructive
            )
            .await["ok"],
            true
        );
        assert_eq!(executor.0.load(Ordering::SeqCst), 2);
        host.call("kiln.greet", json!({ "name": "expiry" }))
            .await
            .unwrap();
        let expired = launcher.calls.lock().unwrap()[4]["_meta"]["summrise_call"]
            .as_str()
            .unwrap()
            .to_owned();
        tokio::time::sleep(Duration::from_millis(5_100)).await;
        assert_eq!(
            call(&endpoint, &broker_token, "kiln.greet", &expired, read).await["ok"],
            false
        );
        assert_eq!(executor.0.load(Ordering::SeqCst), 2);
        host.stop_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stopping_during_start_closes_the_starting_broker() {
        let dir = TempDir::new("plugin-broker-stop-starting");
        let mut launcher = ScriptedLauncher::hello();
        Arc::get_mut(&mut launcher).unwrap().initialize_delay = Duration::from_millis(500);
        let host = recorded_broker_host(&dir, Arc::clone(&launcher), test_options());
        host.start_all().await;
        assert!(wait_until(WAIT, || async { !launcher.specs().is_empty() }).await);
        let endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
        assert_eq!(host.status("kiln").unwrap().state, PluginState::Starting);
        host.stop_all().await;
        assert!(!Path::new(&endpoint).exists());
        assert_eq!(host.status("kiln").unwrap().state, PluginState::Stopped);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_the_host_during_start_closes_the_starting_broker() {
        let dir = TempDir::new("plugin-broker-drop-starting");
        let mut launcher = ScriptedLauncher::hello();
        Arc::get_mut(&mut launcher).unwrap().initialize_delay = Duration::from_millis(500);
        let host = recorded_broker_host(&dir, Arc::clone(&launcher), test_options());
        host.start_all().await;
        assert!(wait_until(WAIT, || async { !launcher.specs().is_empty() }).await);
        let endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
        drop(host);
        assert!(wait_until(WAIT, || async { !Path::new(&endpoint).exists() }).await);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn restart_during_start_replaces_the_old_broker() {
        let dir = TempDir::new("plugin-broker-restart-starting");
        let mut launcher = ScriptedLauncher::hello();
        Arc::get_mut(&mut launcher).unwrap().initialize_delay = Duration::from_millis(200);
        let host = recorded_broker_host(&dir, Arc::clone(&launcher), test_options());
        host.start_all().await;
        assert!(wait_until(WAIT, || async { !launcher.specs().is_empty() }).await);
        let old_endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
        let status = host.restart("kiln").await.unwrap();
        assert_eq!(status.state, PluginState::Running);
        let specs = launcher.specs();
        let new_endpoint = specs.last().unwrap().broker_endpoint.clone().unwrap();
        assert_ne!(old_endpoint, new_endpoint);
        assert!(!Path::new(&old_endpoint).exists());
        assert!(Path::new(&new_endpoint).exists());
        host.stop_all().await;
    }

    #[cfg(unix)]
    #[test]
    fn broker_endpoints_fit_the_unix_socket_path_limit() {
        // `sun_path` is a hard kernel limit (NUL included), so the endpoint is budgeted even when
        // the data directory alone is longer than a socket path may be.
        const SUN_PATH_MAX: usize = if cfg!(target_os = "linux") { 107 } else { 103 };
        let dir = TempDir::new("broker-endpoint-budget");
        let first = prepare_broker_endpoint(dir.as_ref(), "kiln").expect("an endpoint is chosen");
        let second = prepare_broker_endpoint(dir.as_ref(), "kiln").expect("an endpoint is chosen");
        assert!(first.len() <= SUN_PATH_MAX);
        assert!(
            Path::new(&first).starts_with(dir.join("run"))
                || Path::new(&first).starts_with(std::env::temp_dir()),
            "the endpoint is in the run directory or the short fallback: {first}"
        );
        assert_ne!(first, second, "each broker gets its own endpoint");

        let long = dir.join(&"d".repeat(120));
        match prepare_broker_endpoint(&long, "kiln") {
            Ok(endpoint) => assert!(endpoint.len() <= SUN_PATH_MAX),
            // A temp directory that is itself too long is refused with a sentence, not handed to
            // the kernel to fail with a bare `InvalidInput`.
            Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn starting_timeout_closes_the_broker_and_records_failure() {
        let dir = TempDir::new("plugin-broker-start-timeout");
        let mut launcher = ScriptedLauncher::hello();
        Arc::get_mut(&mut launcher).unwrap().initialize_delay = Duration::from_millis(500);
        let mut options = test_options();
        options.startup_timeout = Duration::from_millis(50);
        options.ping_interval = Duration::from_millis(10);
        let host = recorded_broker_host(&dir, Arc::clone(&launcher), options);
        host.start_all().await;
        assert!(wait_until(WAIT, || async { !launcher.specs().is_empty() }).await);
        let endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
        assert!(wait_until(WAIT, || async { !Path::new(&endpoint).exists() }).await);
        assert_eq!(host.status("kiln").unwrap().state, PluginState::Failed);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn removing_during_start_closes_the_broker() {
        let dir = TempDir::new("plugin-broker-remove-starting");
        let mut launcher = ScriptedLauncher::hello();
        Arc::get_mut(&mut launcher).unwrap().initialize_delay = Duration::from_millis(500);
        let host = recorded_broker_host(&dir, Arc::clone(&launcher), test_options());
        host.start_all().await;
        assert!(wait_until(WAIT, || async { !launcher.specs().is_empty() }).await);
        let endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
        host.remove("kiln").await.unwrap();
        assert!(!Path::new(&endpoint).exists());
        assert!(host.status("kiln").is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_late_direct_add_cannot_overwrite_a_newer_restart() {
        let dir = TempDir::new("plugin-broker-stale-add");
        write_ssh_profiles(&dir);
        let mut launcher = ScriptedLauncher::hello();
        {
            let inner = Arc::get_mut(&mut launcher).unwrap();
            inner.initialize_delays =
                Mutex::new(VecDeque::from([Duration::from_millis(400), Duration::ZERO]));
        }
        let host = Arc::new(host_with(&dir, Arc::clone(&launcher), test_options()));
        let source = ssh_plugin_dir(&dir, "kiln");
        let adding = {
            let host = Arc::clone(&host);
            tokio::spawn(async move { host.add(&source).await })
        };
        assert!(wait_until(WAIT, || async { !launcher.specs().is_empty() }).await);
        let old_endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
        host.restart("kiln").await.unwrap();
        let new_endpoint = launcher
            .specs()
            .last()
            .unwrap()
            .broker_endpoint
            .clone()
            .unwrap();
        adding.await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_millis(450)).await;
        assert_eq!(host.status("kiln").unwrap().state, PluginState::Running);
        assert_eq!(launcher.launches.load(Ordering::SeqCst), 2);
        assert!(!Path::new(&old_endpoint).exists());
        assert!(Path::new(&new_endpoint).exists());
        host.stop_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn broker_stops_before_the_mcp_shutdown_grace() {
        let dir = TempDir::new("plugin-broker-stop-order");
        write_ssh_profiles(&dir);
        let launcher = ScriptedLauncher::hello();
        let mut options = test_options();
        options.stop_grace = Duration::from_millis(500);
        let host = Arc::new(host_with(&dir, Arc::clone(&launcher), options));
        host.add(&ssh_plugin_dir(&dir, "kiln"))
            .await
            .expect("the brokered plugin starts");
        let endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
        let stopping = {
            let host = Arc::clone(&host);
            tokio::spawn(async move { host.stop_all().await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!Path::new(&endpoint).exists(), "broker closes before grace");
        stopping.await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn brokered_plugin_crash_closes_the_old_listener_before_restart() {
        let dir = TempDir::new("plugin-broker-crash");
        write_ssh_profiles(&dir);
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        host.add(&ssh_plugin_dir(&dir, "kiln")).await.unwrap();
        host.start_all().await;
        let old_endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
        launcher.die.notify_one();
        assert!(
            wait_until(WAIT, || async {
                launcher.launches.load(Ordering::SeqCst) >= 2
            })
            .await
        );
        let specs = launcher.specs();
        let new_endpoint = specs.last().unwrap().broker_endpoint.clone().unwrap();
        assert_ne!(old_endpoint, new_endpoint);
        assert!(!Path::new(&old_endpoint).exists());
        assert!(Path::new(&new_endpoint).exists());
        host.stop_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn broker_closes_even_when_the_mcp_writer_is_blocked() {
        let dir = TempDir::new("plugin-broker-blocked-writer");
        write_ssh_profiles(&dir);
        let launcher = ScriptedLauncher::hello();
        launcher.block_after_list.store(true, Ordering::SeqCst);
        let host = Arc::new(host_with(&dir, Arc::clone(&launcher), test_options()));
        host.add(&ssh_plugin_dir(&dir, "kiln")).await.unwrap();
        let endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
        let calling = {
            let host = Arc::clone(&host);
            tokio::spawn(async move {
                host.call("kiln.greet", json!({ "name": "x".repeat(1024 * 1024) }))
                    .await
            })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        let stopping = {
            let host = Arc::clone(&host);
            tokio::spawn(async move { host.stop_all().await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !Path::new(&endpoint).exists(),
            "broker closes before writer shutdown"
        );
        calling.abort();
        stopping.abort();
    }

    #[tokio::test]
    async fn a_plugin_without_capability_gets_no_broker_or_call_metadata() {
        let dir = TempDir::new("plugin-no-broker");
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        host.add(&plugin_dir(&dir, "hello"))
            .await
            .expect("the plain plugin starts");
        let spec = launcher.specs().pop().expect("one launch spec");
        assert!(spec.broker_endpoint.is_none());
        assert!(spec.broker_token.is_none());
        assert!(spec.plugin_id.is_none());
        assert!(spec.capabilities.is_empty());
        assert!(spec.env.is_empty());

        host.call("hello.greet", json!({ "name": "Bob" }))
            .await
            .unwrap();
        let calls = launcher.calls.lock().unwrap().clone();
        assert!(calls.last().unwrap()["params"].get("_meta").is_none());
    }

    #[tokio::test]
    async fn an_ssh_exec_plugin_without_a_profile_store_fails_before_launch() {
        let dir = TempDir::new("plugin-broker-no-profiles");
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        let (status, tools) = host
            .add(&ssh_plugin_dir(&dir, "kiln"))
            .await
            .expect("add reports the failed start");
        assert_eq!(status.state, PluginState::Failed);
        assert_eq!(tools, 0);
        assert_eq!(launcher.launches.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_plugin_lifecycle_is_published_on_the_bus() {
        let dir = TempDir::new("plugin-bus");
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        let bus =
            Arc::new(summrise_bus::Bus::open(dir.join("journal")).expect("the journal opens"));
        host.attach_bus(Arc::clone(&bus));
        let mut events = bus.subscribe(1).expect("the journal replays");

        host.add(&plugin_dir(&dir, "hello"))
            .await
            .expect("the plugin starts");

        let expected = json!({ "id": "com.example.hello", "namespace": "hello" });
        let starting = events.next().await.expect("plugin.starting");
        assert_eq!(starting.kind, "plugin.starting");
        assert_eq!(starting.payload, expected);

        let ready = events.next().await.expect("plugin.ready");
        assert_eq!(ready.kind, "plugin.ready");
        assert_eq!(ready.payload, expected);

        let registered = events.next().await.expect("plugin.tools_changed");
        assert_eq!(registered.kind, "plugin.tools_changed");
        assert_eq!(registered.payload, expected);

        host.remove("hello").await.expect("the plugin is removed");

        let stopped = events.next().await.expect("plugin.stopped");
        assert_eq!(stopped.kind, "plugin.stopped");
        assert_eq!(stopped.payload, expected);

        let unregistered = events.next().await.expect("plugin.tools_changed");
        assert_eq!(unregistered.kind, "plugin.tools_changed");
        assert_eq!(unregistered.payload, expected);
    }

    #[tokio::test]
    async fn a_failed_start_publishes_its_reason_on_the_bus() {
        let dir = TempDir::new("plugin-bus-failure");
        let launcher = ScriptedLauncher::hello();
        launcher.fail_initialize.store(true, Ordering::SeqCst);
        let host = host(&dir, Arc::clone(&launcher));
        let bus =
            Arc::new(summrise_bus::Bus::open(dir.join("journal")).expect("the journal opens"));
        host.attach_bus(Arc::clone(&bus));
        let mut events = bus.subscribe(1).expect("the journal replays");

        let (status, tools) = host
            .add(&plugin_dir(&dir, "hello"))
            .await
            .expect("a failed handshake is a status, not a failed install");
        assert_eq!(status.state, PluginState::Failed);
        assert_eq!(tools, 0);

        let starting = events.next().await.expect("plugin.starting");
        assert_eq!(starting.kind, "plugin.starting");
        let failed = events.next().await.expect("plugin.failed");
        assert_eq!(failed.kind, "plugin.failed");
        assert_eq!(failed.payload["id"], "com.example.hello");
        assert_eq!(failed.payload["namespace"], "hello");
        assert!(
            failed.payload["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("handshake")),
            "the reason is the sentence the code already has: {:?}",
            failed.payload["reason"]
        );
    }

    #[tokio::test]
    async fn an_initialize_failure_returns_a_failed_status_and_writes_no_record() {
        let dir = TempDir::new("plugin-init-failure");
        let launcher = ScriptedLauncher::hello();
        launcher.fail_initialize.store(true, Ordering::SeqCst);
        let host = host(&dir, Arc::clone(&launcher));
        let source = plugin_dir(&dir, "hello");

        let (status, tools) = host
            .add(&source)
            .await
            .expect("a plugin that will not start is a status, not a failed install");
        assert_eq!(status.state, PluginState::Failed);
        assert_eq!(tools, 0);
        assert!(
            status
                .last_error
                .as_deref()
                .is_some_and(|error| error.contains("handshake")),
            "the sentence names the handshake: {:?}",
            status.last_error
        );
        assert!(
            host.list().await.is_empty(),
            "a failed start is not recorded"
        );
        assert!(
            !dir.join("data").join("plugins.json").exists(),
            "nothing is promised for the next boot"
        );
        assert!(
            launcher.kills.load(Ordering::SeqCst) >= 1,
            "the child that failed its handshake is not left running"
        );
    }

    #[tokio::test]
    async fn a_namespace_that_is_a_built_in_capability_is_refused_and_nothing_is_spawned() {
        let dir = TempDir::new("plugin-reserved-namespace");
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        let source = plugin_dir(&dir, "files");

        let error = host
            .add(&source)
            .await
            .expect_err("a plugin cannot take the files capability's namespace");
        assert!(
            matches!(&error, PluginError::ReservedNamespace { namespace } if namespace == "files"),
            "{error:?}"
        );
        assert_eq!(error.code(), "PLUGIN_NAMESPACE_RESERVED");
        assert!(error.to_string().contains("files"), "{error}");
        assert_eq!(
            launcher.launches.load(Ordering::SeqCst),
            0,
            "the reserved namespace is refused before a process is started"
        );
        assert!(host.list().await.is_empty());
    }

    #[tokio::test]
    async fn a_recorded_plugin_that_collides_with_a_built_in_fails_instead_of_starting() {
        let dir = TempDir::new("plugin-builtin-collision");
        let source = plugin_dir(&dir, "files");
        write_registry(&dir, vec![record_for(&source)]);
        let launcher = ScriptedLauncher::new(vec![json!({
            "name": "read",
            "inputSchema": { "type": "object" }
        })]);
        let host = host_with(&dir, Arc::clone(&launcher), test_options());

        host.start_all().await;

        assert!(
            wait_until(WAIT, || is_state(&host, "files", PluginState::Failed)).await,
            "a hand-edited record cannot shadow files.read: {:?}",
            host.status("files")
        );
        let status = host.status("files").expect("the record is still listed");
        assert!(
            status
                .last_error
                .as_deref()
                .is_some_and(|error| error.contains("built-in capabilities")),
            "{:?}",
            status.last_error
        );
        assert!(
            host.tools().is_empty(),
            "a failed plugin advertises nothing"
        );
        assert!(launcher.kills.load(Ordering::SeqCst) >= 1);
    }

    #[tokio::test]
    async fn a_dead_plugin_leaves_the_catalogue_restarts_and_comes_back() {
        let dir = TempDir::new("plugin-crash-restart");
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        let source = plugin_dir(&dir, "hello");
        host.add(&source).await.expect("the plugin starts");
        host.start_all().await;
        assert_eq!(host.tools().len(), 1);

        // The peer stops, exactly as a crashed child's stdout would close.
        launcher.die.notify_one();

        assert!(
            wait_until(WAIT, || async {
                !is_state(&host, "hello", PluginState::Running).await
                    || launcher.launches.load(Ordering::SeqCst) >= 2
            })
            .await,
            "the death is noticed: {:?}",
            host.status("hello")
        );
        assert!(
            wait_until(WAIT, || async {
                is_state(&host, "hello", PluginState::Running).await
                    && launcher.launches.load(Ordering::SeqCst) >= 2
                    && host.tools().len() == 1
            })
            .await,
            "the plugin comes back and its tools return: {:?}",
            host.status("hello")
        );

        let log = host
            .logs("hello", 200)
            .await
            .expect("the log is readable")
            .join("\n");
        assert!(log.contains("exited"), "the log has the death: {log}");
        assert!(log.contains("started"), "the log has the restart: {log}");
    }

    #[tokio::test]
    async fn three_missed_pings_restart_the_plugin() {
        let dir = TempDir::new("plugin-health");
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        let source = plugin_dir(&dir, "hello");
        host.add(&source).await.expect("the plugin starts");
        host.start_all().await;

        launcher.ignore_pings.store(true, Ordering::SeqCst);
        assert!(
            wait_until(WAIT, || async {
                launcher.launches.load(Ordering::SeqCst) >= 2
            })
            .await,
            "three missed pings restart the plugin: {:?}",
            host.status("hello")
        );
        launcher.ignore_pings.store(false, Ordering::SeqCst);
        assert!(
            wait_until(WAIT, || async {
                is_state(&host, "hello", PluginState::Running).await
            })
            .await,
            "the restarted plugin is healthy: {:?}",
            host.status("hello")
        );

        let log = host.logs("hello", 200).await.expect("the log is readable");
        let log = log.join("\n");
        assert!(log.contains("ping 1/3 failed"), "{log}");
        assert!(log.contains("stopped answering pings"), "{log}");
    }

    #[tokio::test]
    async fn an_in_flight_call_fails_with_exited_when_the_peer_dies() {
        let dir = TempDir::new("plugin-call-death");
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        let source = plugin_dir(&dir, "hello");
        host.add(&source).await.expect("the plugin starts");
        host.start_all().await;

        launcher.drop_on_call.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        let error = host
            .call("hello.greet", json!({ "name": "Bob" }))
            .await
            .expect_err("the peer closed instead of answering");
        assert!(
            matches!(&error, PluginError::Exited { namespace } if namespace == "hello"),
            "{error:?}"
        );
        assert_eq!(error.code(), "PLUGIN_EXITED");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "a dead peer fails the call now, not at the 2 s deadline: {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn a_slow_call_times_out_without_killing_the_plugin() {
        let dir = TempDir::new("plugin-call-timeout");
        let launcher = ScriptedLauncher::hello();
        let mut options = test_options();
        options.call_timeout = Duration::from_millis(100);
        let host = host_with(&dir, Arc::clone(&launcher), options);
        let source = plugin_dir(&dir, "hello");
        host.add(&source).await.expect("the plugin starts");

        launcher.ignore_calls.store(true, Ordering::SeqCst);
        let error = host
            .call("hello.greet", json!({ "name": "Bob" }))
            .await
            .expect_err("the plugin never answered");
        assert!(
            matches!(
                &error,
                PluginError::Timeout {
                    namespace,
                    method,
                    ..
                } if namespace == "hello" && method == "tools/call"
            ),
            "{error:?}"
        );
        assert_eq!(error.code(), "PLUGIN_TIMEOUT");
        assert!(
            error.to_string().contains("hello"),
            "the sentence names it: {error}"
        );
        assert_eq!(
            host.status("hello").map(|status| status.state),
            Some(PluginState::Running),
            "a slow call does not take the plugin down"
        );
        assert_eq!(
            launcher.kills.load(Ordering::SeqCst),
            0,
            "a slow call does not kill the plugin"
        );

        launcher.ignore_calls.store(false, Ordering::SeqCst);
        let text = host
            .call("hello.greet", json!({ "name": "Bob" }))
            .await
            .expect("the next call answers");
        assert_eq!(text, "greet says hi Bob");
    }

    #[tokio::test]
    async fn remove_forgets_the_record_stops_the_process_and_never_deletes_the_source() {
        let dir = TempDir::new("plugin-remove");
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        let source = plugin_dir(&dir, "hello");
        host.add(&source).await.expect("the plugin starts");

        let status = host.remove("hello").await.expect("the plugin is removed");
        assert_eq!(status.state, PluginState::Stopped);
        assert!(host.list().await.is_empty());
        assert!(host.tools().is_empty());
        assert!(
            source.join(MANIFEST_FILE).is_file(),
            "removing forgets the record; the operator's files stay"
        );
        assert!(launcher.kills.load(Ordering::SeqCst) >= 1);

        let registry: Value = serde_json::from_str(
            &fs::read_to_string(dir.join("data").join("plugins.json")).expect("written"),
        )
        .expect("JSON");
        assert_eq!(
            registry["plugins"],
            json!([]),
            "the record is gone from the registry"
        );

        let error = host.remove("hello").await.expect_err("already removed");
        assert!(matches!(error, PluginError::NotFound { .. }), "{error:?}");
    }

    #[tokio::test]
    async fn the_start_budget_fails_permanently_until_a_manual_restart_resets_it() {
        let dir = TempDir::new("plugin-start-budget");
        let source = plugin_dir(&dir, "hello");
        write_registry(&dir, vec![record_for(&source)]);
        let launcher = ScriptedLauncher::hello();
        launcher.fail_initialize.store(true, Ordering::SeqCst);
        let mut options = test_options();
        options.max_starts = 2;
        options.retry_base = Duration::from_millis(10);
        options.retry_cap = Duration::from_millis(20);
        let host = host_with(&dir, Arc::clone(&launcher), options);

        host.start_all().await;
        assert!(
            wait_until(WAIT, || async {
                launcher.launches.load(Ordering::SeqCst) >= 2
                    && is_state(&host, "hello", PluginState::Failed).await
            })
            .await,
            "two failed starts exhaust the budget: {:?}",
            host.status("hello")
        );
        // Stay quiet for longer than the retry delay: the budget says stop, not retry forever.
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(
            launcher.launches.load(Ordering::SeqCst),
            2,
            "a permanent failure does not keep spawning: {:?}",
            host.status("hello")
        );

        launcher.fail_initialize.store(false, Ordering::SeqCst);
        let status = host
            .restart("hello")
            .await
            .expect("a manual restart ignores the spent budget");
        assert_eq!(status.state, PluginState::Running);
        assert_eq!(launcher.launches.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn add_refuses_a_duplicate_a_missing_manifest_and_an_unresolvable_command() {
        let dir = TempDir::new("plugin-add-refusals");
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        let source = plugin_dir(&dir, "hello");
        host.add(&source).await.expect("the first add starts");

        let error = host.add(&source).await.expect_err("the namespace is taken");
        assert!(
            matches!(&error, PluginError::Duplicate { field, .. } if *field == "namespace"),
            "{error:?}"
        );

        let missing = dir.join("plugins").join("empty");
        fs::create_dir_all(&missing).expect("the directory is creatable");
        let error = host
            .add(&missing)
            .await
            .expect_err("there is no plugin.json");
        assert!(matches!(error, PluginError::Manifest { .. }), "{error:?}");

        let invalid = dir.join("plugins").join("invalid");
        fs::create_dir_all(&invalid).expect("the directory is creatable");
        let command = std::env::current_exe().unwrap().display().to_string();
        fs::write(
            invalid.join(MANIFEST_FILE),
            json!({
                "id": "com.example.invalid",
                "namespace": "Bad",
                "name": "Bad",
                "version": "0.1.0",
                "command": [command],
            })
            .to_string(),
        )
        .expect("the manifest is written");
        let error = host
            .add(&invalid)
            .await
            .expect_err("the namespace rule fails");
        assert!(matches!(error, PluginError::Manifest { .. }), "{error:?}");
        assert!(error.to_string().contains("namespace"), "{error}");

        let bad_command = dir.join("plugins").join("bad-command");
        fs::create_dir_all(&bad_command).expect("the directory is creatable");
        fs::write(
            bad_command.join(MANIFEST_FILE),
            json!({
                "id": "com.example.bad-command",
                "namespace": "bad-command",
                "name": "Bad command",
                "version": "0.1.0",
                "command": ["definitely-not-a-real-command-for-this-test"],
            })
            .to_string(),
        )
        .expect("the manifest is written");
        let error = host
            .add(&bad_command)
            .await
            .expect_err("a command that does not resolve is refused");
        assert!(
            matches!(&error, PluginError::CommandMissing { command } if command == "definitely-not-a-real-command-for-this-test"),
            "{error:?}"
        );

        assert_eq!(
            launcher.launches.load(Ordering::SeqCst),
            1,
            "only the valid plugin was started"
        );
        assert_eq!(host.list().await.len(), 1);
    }

    #[tokio::test]
    async fn the_registry_is_written_atomically_and_sorted_by_namespace() {
        let dir = TempDir::new("plugin-registry");
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        host.add(&plugin_dir(&dir, "zulu"))
            .await
            .expect("zulu starts");
        host.add(&plugin_dir(&dir, "alpha"))
            .await
            .expect("alpha starts");

        let data = dir.join("data");
        let registry: Value = serde_json::from_str(
            &fs::read_to_string(data.join("plugins.json")).expect("the registry is written"),
        )
        .expect("the registry is JSON");
        assert_eq!(registry["version"], 1);
        let namespaces: Vec<&str> = registry["plugins"]
            .as_array()
            .expect("plugins is an array")
            .iter()
            .map(|record| {
                record["manifest"]["namespace"]
                    .as_str()
                    .expect("a namespace")
            })
            .collect();
        assert_eq!(namespaces, ["alpha", "zulu"], "sorted by namespace");

        let leftovers: Vec<String> = fs::read_dir(&data)
            .expect("the data directory is readable")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "plugins.json" && name != "logs")
            .collect();
        assert!(
            leftovers.is_empty(),
            "no temporary registry file is left behind: {leftovers:?}"
        );
    }

    #[tokio::test]
    async fn load_lists_recorded_plugins_as_stopped_and_starts_them_with_start_all() {
        let dir = TempDir::new("plugin-load");
        let source = plugin_dir(&dir, "hello");
        write_registry(&dir, vec![record_for(&source)]);
        let launcher = ScriptedLauncher::hello();
        let host = host_with(&dir, Arc::clone(&launcher), test_options());

        let listed = host.list().await;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].state, PluginState::Stopped);
        assert_eq!(listed[0].tools, 0);
        assert_eq!(
            launcher.launches.load(Ordering::SeqCst),
            0,
            "loading the registry starts nothing"
        );
        assert!(host
            .logs("hello", 10)
            .await
            .expect("a missing log is an empty read")
            .is_empty());

        host.start_all().await;
        assert!(
            wait_until(WAIT, || is_state(&host, "hello", PluginState::Running)).await,
            "start_all starts the recorded plugins: {:?}",
            host.status("hello")
        );
    }

    #[tokio::test]
    async fn an_empty_data_directory_is_an_empty_host() {
        let dir = TempDir::new("plugin-empty");
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));

        assert!(host.list().await.is_empty());
        assert!(host.tools().is_empty());
        assert_eq!(host.destructive("hello.greet"), None);
        let error = host.logs("hello", 10).await.expect_err("no such plugin");
        assert!(matches!(error, PluginError::NotFound { .. }), "{error:?}");
    }

    #[tokio::test]
    async fn stop_all_stops_every_plugin_and_leaves_no_live_child() {
        let dir = TempDir::new("plugin-stop-all");
        let launcher = ScriptedLauncher::hello();
        let host = host(&dir, Arc::clone(&launcher));
        host.add(&plugin_dir(&dir, "alpha"))
            .await
            .expect("alpha starts");
        host.add(&plugin_dir(&dir, "beta"))
            .await
            .expect("beta starts");
        assert_eq!(host.tools().len(), 2);

        host.stop_all().await;

        for namespace in ["alpha", "beta"] {
            assert_eq!(
                host.status(namespace).map(|status| status.state),
                Some(PluginState::Stopped),
                "{namespace} is stopped"
            );
        }
        assert!(host.tools().is_empty());
        assert_eq!(
            launcher.kills.load(Ordering::SeqCst),
            2,
            "every child was killed"
        );

        host.stop_all().await; // idempotent
    }
}
