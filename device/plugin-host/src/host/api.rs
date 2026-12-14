//! The public host API: loading, the supervisor's lifecycle, and the per-plugin operations
//! the device calls.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};
use summrise_core::plugins::{ManifestError, PluginManifest, MANIFEST_FILE};

use super::inner::{
    advertised_name, log_path, now_ms, registered_tool_names, resolve_executable, state_of,
    status_of, stop_live, view_of, Entry, HostState, Inner, Live, Phase,
};
use super::registry::{load_registry, persist, PluginRecord};
use super::{
    Launcher, Options, PluginError, PluginHost, PluginInspection, PluginState, PluginStatus,
    PluginToolView, ProcessLauncher,
};
use crate::logs::{self, LogSink};
use crate::session::PluginTool;

impl PluginHost {
    /// Read the registry under `data_dir`; start nothing.
    ///
    /// Boot is [`Self::start_all`]; a host with no `plugins.json` is an empty host and a log line,
    /// not an error, because most devices have no plugins.
    pub fn load(data_dir: &Path) -> PluginHost {
        PluginHost::with_launcher(data_dir, Arc::new(ProcessLauncher), Options::default())
    }

    /// The same, with a launcher and timings a test controls.
    pub(crate) fn with_launcher(
        data_dir: &Path,
        launcher: Arc<dyn Launcher>,
        options: Options,
    ) -> PluginHost {
        let (records, note) = load_registry(data_dir);
        if let Some(note) = note {
            eprintln!("summrise-device: {note}");
        }
        let mut plugins = BTreeMap::new();
        for record in records {
            let namespace = record.manifest.namespace.clone();
            let log = LogSink::to_file(log_path(data_dir, &namespace));
            plugins.insert(namespace, Entry::new(record, log));
        }
        PluginHost {
            inner: Arc::new(Inner {
                data_dir: data_dir.to_path_buf(),
                options,
                launcher,
                state: Mutex::new(HostState { plugins }),
                wake: Arc::new(tokio::sync::Notify::new()),
                stopping: Arc::new(AtomicBool::new(false)),
                supervisor: Mutex::new(None),
                start_tasks: Mutex::new(HashMap::new()),
                #[cfg(test)]
                executor_override: Mutex::new(None),
                bus: OnceLock::new(),
            }),
            bus: OnceLock::new(),
        }
    }

    /// Attach the process's event bus. The first attach wins; a second is ignored.
    pub fn attach_bus(&self, bus: Arc<summrise_bus::Bus>) {
        if self.bus.set(Arc::clone(&bus)).is_ok() {
            let _ = self.inner.bus.set(bus);
        }
    }

    /// Publish one lifecycle event when a bus is attached. The journal's failure is not the
    /// plugin's failure: the transition already happened.
    fn publish(&self, kind: &str, payload: Value) {
        if let Some(bus) = self.bus.get() {
            let _ = bus.publish(kind, payload);
        }
    }

    /// Start every registered plugin and keep watching them.
    ///
    /// Returns before the plugins are `Running`: a device must not delay its HTTP surface on a
    /// plugin that takes its 10 s to initialize. The supervisor's first tick starts them, and their
    /// state is visible as `starting` until then.
    pub async fn start_all(&self) {
        self.inner.ensure_supervisor();
        self.inner.wake.notify_one();
    }

    /// Every installed plugin, in namespace order.
    pub async fn list(&self) -> Vec<PluginStatus> {
        self.inner.state().plugins.values().map(status_of).collect()
    }

    /// One plugin, or `None`. Tests and diagnostics read a single row; the catalogue uses `list`.
    #[cfg(test)]
    pub fn status(&self, namespace: &str) -> Option<PluginStatus> {
        self.inner.state().plugins.get(namespace).map(status_of)
    }

    /// The namespaced tools of every running plugin, sorted by namespace and then by tool name.
    pub fn tools(&self) -> Vec<PluginToolView> {
        let state = self.inner.state();
        let mut views = Vec::new();
        for entry in state.plugins.values() {
            if !entry.is_running() {
                continue;
            }
            for tool in &entry.tools {
                views.push(view_of(entry, tool));
            }
        }
        views
    }

    /// The destructive flag for one namespaced plugin tool, or `None` when no running plugin
    /// advertises it. `None` is a denial, exactly as it is for a name outside the registry.
    pub fn destructive(&self, tool: &str) -> Option<bool> {
        let (namespace, _) = tool.split_once('.')?;
        let state = self.inner.state();
        let entry = state.plugins.get(namespace)?;
        if !entry.is_running() {
            return None;
        }
        entry
            .tools
            .iter()
            .find(|candidate| advertised_name(entry, candidate).as_deref() == Some(tool))
            .map(PluginTool::destructive)
    }

    /// Whether `namespace` belongs to a running plugin. The dispatcher uses this to decide whether
    /// a name it does not know is a plugin tool.
    pub fn is_running(&self, namespace: &str) -> bool {
        self.inner
            .state()
            .plugins
            .get(namespace)
            .is_some_and(Entry::is_running)
    }

    /// Read one plugin directory's manifest, starting nothing and writing nothing.
    ///
    /// This is the add sheet's check-on-blur: the operator learns the path is wrong (or the namespace
    /// is taken later, at add) before the trust sentence is agreed to. The two failure modes the
    /// caller can act on are split from "invalid manifest" so the sentence can name the missing file.
    pub async fn inspect(&self, source: &Path) -> Result<PluginInspection, PluginError> {
        let given = source.display().to_string();
        let canonical = fs::canonicalize(source).map_err(|_| PluginError::InspectNotFound {
            path: given.clone(),
        })?;
        if !canonical.is_dir() {
            return Err(PluginError::InspectNotFound { path: given });
        }
        let manifest_path = canonical.join(MANIFEST_FILE);
        let text = match fs::read_to_string(&manifest_path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(PluginError::InspectNoManifest {
                    path: canonical.display().to_string(),
                });
            }
            Err(error) => {
                return Err(PluginError::InspectInvalidManifest {
                    path: canonical.display().to_string(),
                    error: ManifestError::Malformed {
                        detail: error.to_string(),
                    },
                });
            }
        };
        let manifest = PluginManifest::parse(&text)
            .and_then(|manifest| manifest.check().map(|()| manifest))
            .map_err(|error| PluginError::InspectInvalidManifest {
                path: canonical.display().to_string(),
                error,
            })?;
        Ok(PluginInspection {
            id: manifest.id,
            namespace: manifest.namespace,
            name: manifest.name,
            version: manifest.version,
            description: manifest.description,
        })
    }

    /// Install the plugin directory at `source`: validate, start, check for collisions, persist.
    ///
    /// The record is written only after the handshake and the collision check succeed, so a manifest
    /// whose process never answers is not recorded and does not fail the same way on every boot.
    /// A plugin that speaks the protocol but fails its handshake comes back as a `failed` status
    /// (with `last_error`) and no record; a namespace or tool collision is refused with an error.
    pub async fn add(&self, source: &Path) -> Result<(PluginStatus, usize), PluginError> {
        let source_text = source.display().to_string();
        let canonical = fs::canonicalize(source).map_err(|error| PluginError::InvalidPath {
            path: source_text.clone(),
            detail: error.to_string(),
        })?;
        if !canonical.is_dir() {
            return Err(PluginError::InvalidPath {
                path: source_text,
                detail: "it is not a directory".to_owned(),
            });
        }
        let manifest_path = canonical.join(MANIFEST_FILE);
        let text = fs::read_to_string(&manifest_path).map_err(|error| PluginError::Manifest {
            path: manifest_path.display().to_string(),
            detail: error.to_string(),
        })?;
        let manifest = PluginManifest::parse(&text)
            .and_then(|manifest| manifest.check().map(|()| manifest))
            .map_err(|error| PluginError::Manifest {
                path: manifest_path.display().to_string(),
                detail: error.to_string(),
            })?;
        if summrise_core::registry::CAPABILITIES
            .iter()
            .any(|capability| capability.name == manifest.namespace)
        {
            return Err(PluginError::ReservedNamespace {
                namespace: manifest.namespace.clone(),
            });
        }
        resolve_executable(&canonical, &manifest.command[0]).map_err(|()| {
            PluginError::CommandMissing {
                command: manifest.command[0].clone(),
            }
        })?;

        let namespace = manifest.namespace.clone();
        let record = PluginRecord {
            manifest,
            path: canonical.display().to_string(),
            installed_at_ms: now_ms(),
        };
        let log = LogSink::to_file(log_path(&self.inner.data_dir, &namespace));
        {
            let mut state = self.inner.state();
            if let Some(existing) = state.plugins.get(&namespace) {
                return Err(PluginError::Duplicate {
                    field: "namespace",
                    value: existing.record.manifest.namespace.clone(),
                });
            }
            if let Some(existing) = state
                .plugins
                .values()
                .find(|entry| entry.record.manifest.id == record.manifest.id)
            {
                return Err(PluginError::Duplicate {
                    field: "id",
                    value: existing.record.manifest.id.clone(),
                });
            }
            log.line(format!(
                "summrise: adding plugin {namespace} from {}",
                record.path
            ));
            state
                .plugins
                .insert(namespace.clone(), Entry::new(record, log));
        }

        let result = self.inner.attempt_start(&namespace, false).await;
        let status = match result {
            Ok(status) => status,
            Err(error) => {
                self.inner.discard(&namespace).await;
                return Err(error);
            }
        };
        if status.state != PluginState::Running {
            self.inner.discard(&namespace).await;
            return Ok((status, 0));
        }

        // Persist after the handshake: the record promises a plugin that can be started.
        if let Err(error) = self.inner.persist() {
            self.inner.discard(&namespace).await;
            return Err(PluginError::Io {
                namespace: status.namespace.clone(),
                detail: format!("the plugin registry could not be written: {error}"),
            });
        }
        if let Some(entry) = self.inner.state().plugins.get(&namespace) {
            entry.log.line(format!(
                "summrise: plugin {namespace} installed; its source stays at {}",
                status.path
            ));
        }
        if status.tools > 0 {
            self.publish(
                "plugin.tools_changed",
                json!({ "id": &status.id, "namespace": &status.namespace }),
            );
        }
        Ok((status.clone(), status.tools))
    }

    /// Forget the record and stop the process. The source directory is never touched (v1 registers a
    /// path; removal forgets it).
    pub async fn remove(&self, namespace: &str) -> Result<PluginStatus, PluginError> {
        self.inner.abort_start(namespace);
        let (live, starting_broker, had_live, removed_tools, id, status, log) = {
            let mut state = self.inner.state();
            if !state.plugins.contains_key(namespace) {
                return Err(PluginError::NotFound {
                    namespace: namespace.to_owned(),
                });
            }
            let others: Vec<PluginRecord> = state
                .plugins
                .values()
                .filter(|entry| entry.record.manifest.namespace != namespace)
                .map(|entry| entry.record.clone())
                .collect();
            persist(&self.inner.data_dir, &others).map_err(|error| PluginError::Io {
                namespace: namespace.to_owned(),
                detail: format!("the plugin registry could not be written: {error}"),
            })?;
            let mut entry = state
                .plugins
                .remove(namespace)
                .expect("the entry was just found under the same lock");
            let live = entry.live.take();
            let starting_broker = entry.starting_broker.take();
            let had_live = live.is_some();
            let removed_tools = entry.tools.len();
            let id = entry.record.manifest.id.clone();
            entry.phase = Phase::Stopped;
            entry.tools.clear();
            let log = entry.log.clone();
            (
                live,
                starting_broker,
                had_live,
                removed_tools,
                id,
                status_of(&entry),
                log,
            )
        };
        if let Some(broker) = starting_broker {
            broker.stop();
        }
        if let Some(live) = live {
            stop_live(live, self.inner.options.stop_grace).await;
        }
        if had_live {
            self.publish(
                "plugin.stopped",
                json!({ "id": &id, "namespace": &status.namespace }),
            );
        }
        if removed_tools > 0 {
            self.publish(
                "plugin.tools_changed",
                json!({ "id": &id, "namespace": &status.namespace }),
            );
        }
        log.line(format!(
            "summrise: plugin {namespace} removed from the device; its files were not touched"
        ));
        Ok(status)
    }

    /// Stop and start one plugin now, resetting the start budget. A manual restart is the operator's
    /// answer to "failed until restarted".
    pub async fn restart(&self, namespace: &str) -> Result<PluginStatus, PluginError> {
        self.inner.abort_start(namespace);
        let (live, starting_broker, had_live, id, before, log) = {
            let mut state = self.inner.state();
            let Some(entry) = state.plugins.get_mut(namespace) else {
                return Err(PluginError::NotFound {
                    namespace: namespace.to_owned(),
                });
            };
            let before = registered_tool_names(entry);
            let live = entry.live.take();
            let starting_broker = entry.starting_broker.take();
            entry.generation = entry.generation.wrapping_add(1);
            let had_live = live.is_some();
            let id = entry.record.manifest.id.clone();
            entry.phase = Phase::Stopped;
            entry.tools.clear();
            entry.starts.clear();
            entry.failures = 0;
            entry.last_error = None;
            (
                live,
                starting_broker,
                had_live,
                id,
                before,
                entry.log.clone(),
            )
        };
        if let Some(broker) = starting_broker {
            broker.stop();
        }
        if let Some(live) = live {
            stop_live(live, self.inner.options.stop_grace).await;
        }
        if had_live {
            self.publish(
                "plugin.stopped",
                json!({ "id": &id, "namespace": namespace }),
            );
        }
        log.line(format!("summrise: plugin {namespace} restart asked for"));
        let result = self.inner.attempt_start(namespace, true).await;
        let after = {
            let state = self.inner.state();
            state
                .plugins
                .get(namespace)
                .map(registered_tool_names)
                .unwrap_or_default()
        };
        if before != after {
            self.publish(
                "plugin.tools_changed",
                json!({ "id": &id, "namespace": namespace }),
            );
        }
        result
    }

    /// The last `lines` lines of a plugin's log.
    pub async fn logs(&self, namespace: &str, lines: usize) -> Result<Vec<String>, PluginError> {
        let path = {
            let state = self.inner.state();
            if !state.plugins.contains_key(namespace) {
                return Err(PluginError::NotFound {
                    namespace: namespace.to_owned(),
                });
            }
            log_path(&self.inner.data_dir, namespace)
        };
        tokio::task::spawn_blocking(move || logs::tail(&path, lines))
            .await
            .map_err(|error| PluginError::Io {
                namespace: namespace.to_owned(),
                detail: format!("the log read failed: {error}"),
            })?
            .map_err(|error| PluginError::Io {
                namespace: namespace.to_owned(),
                detail: error.to_string(),
            })
    }

    /// Call one namespaced plugin tool.
    ///
    /// One call per plugin at a time (the call lock): a plugin is a small MCP server, and two
    /// concurrent calls would interleave its answers with no protocol-level reason. A slow call is
    /// bounded by [`Options::call_timeout`] and does **not** kill the plugin; only a death or three
    /// missed pings does.
    pub async fn call(&self, tool: &str, arguments: Value) -> Result<String, PluginError> {
        let Some((namespace, local)) = tool.split_once('.') else {
            return Err(PluginError::ToolNotFound {
                tool: tool.to_owned(),
            });
        };
        let (session, call_lock, broker_registry, plugin_id, destructive) = {
            let state = self.inner.state();
            let Some(entry) = state.plugins.get(namespace) else {
                return Err(PluginError::NotFound {
                    namespace: namespace.to_owned(),
                });
            };
            if !entry.is_running() {
                return Err(PluginError::NotRunning {
                    namespace: namespace.to_owned(),
                    state: state_of(&entry.phase).as_str(),
                });
            }
            let Some(live) = entry.live.as_ref() else {
                return Err(PluginError::NotRunning {
                    namespace: namespace.to_owned(),
                    state: state_of(&entry.phase).as_str(),
                });
            };
            let Some(candidate) = entry
                .tools
                .iter()
                .find(|candidate| advertised_name(entry, candidate).as_deref() == Some(tool))
            else {
                return Err(PluginError::ToolNotFound {
                    tool: tool.to_owned(),
                });
            };
            let destructive = candidate.destructive();
            let broker_registry = live
                .broker
                .as_ref()
                .map(|broker| Arc::clone(&broker.registry));
            let plugin_id = entry.record.manifest.id.clone();
            (
                Arc::clone(&live.session),
                Arc::clone(&entry.call_lock),
                broker_registry,
                plugin_id,
                destructive,
            )
        };

        let _one_at_a_time = call_lock.lock().await;
        let meta = broker_registry.map(|registry| {
            let token = registry.issue(
                &plugin_id,
                tool,
                destructive,
                self.inner.options.call_timeout + Duration::from_secs(5),
            );
            json!({ "summrise_call": token })
        });
        match session
            // The plugin knows its own tool names, not the device's namespace: send `greet`, not
            // `hello.greet`. The namespaced name is what the device advertises and audits.
            .call_tool_with_meta(local, arguments, meta, self.inner.options.call_timeout)
            .await
        {
            Ok(text) => Ok(text),
            Err(error) => {
                let error = PluginError::from_session(namespace, error);
                // A death is a lifecycle fact, not just a failed call: schedule the restart now
                // rather than waiting for the next tick to notice the closed stream.
                if matches!(error, PluginError::Exited { .. } | PluginError::Io { .. }) {
                    self.inner
                        .fail_restart(namespace, "exited while a call was in flight")
                        .await;
                }
                Err(error)
            }
        }
    }

    /// Stop every plugin and end supervision. The device calls this on shutdown.
    pub async fn stop_all(&self) {
        self.inner.stopping.store(true, Ordering::Release);
        self.inner.wake.notify_waiters();
        if let Some(handle) = self
            .inner
            .supervisor
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
        self.inner.abort_all_starts();
        let mut stopped = Vec::new();
        let mut brokers = Vec::new();
        let lives: Vec<Live> = {
            let mut state = self.inner.state();
            state
                .plugins
                .values_mut()
                .filter_map(|entry| {
                    entry.phase = Phase::Stopped;
                    entry.generation = entry.generation.wrapping_add(1);
                    entry.tools.clear();
                    if let Some(broker) = entry.starting_broker.take() {
                        brokers.push(broker);
                    }
                    let live = entry.live.take();
                    if live.is_some() {
                        stopped.push((
                            entry.record.manifest.id.clone(),
                            entry.record.manifest.namespace.clone(),
                        ));
                    }
                    live
                })
                .collect()
        };
        for broker in brokers {
            broker.stop();
        }
        let grace = self.inner.options.stop_grace;
        let mut stopping = tokio::task::JoinSet::new();
        for live in lives {
            stopping.spawn(async move {
                stop_live(live, grace).await;
            });
        }
        while stopping.join_next().await.is_some() {}
        for (id, namespace) in stopped {
            self.publish(
                "plugin.stopped",
                json!({ "id": id, "namespace": namespace }),
            );
        }
    }
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        // The supervisor holds a `Weak`; ending it here means the last `Arc<Inner>` can drop, and the
        // live children (kill_on_drop) with it. `stop_all` is the orderly version.
        self.inner.stopping.store(true, Ordering::Release);
        self.inner.wake.notify_waiters();
        if let Some(handle) = self
            .inner
            .supervisor
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            handle.abort();
        }
        self.inner.abort_all_starts();
    }
}
