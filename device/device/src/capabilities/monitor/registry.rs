//! The one monitor registry: the watched targets, their samples, and one probe task each.
//!
//! Split from `monitor.rs` (second cut). `super::*` brings the parent imports and helpers.

use super::*;

/// The device's one monitor registry: targets, their samples, and one probe task per target.
pub struct MonitorRegistry {
    /// `<data>/monitors.json`.
    path: PathBuf,
    limits: Limits,
    /// Built once; `None` only when the TLS/HTTP stack refused to initialize, in which case an
    /// HTTP probe is DOWN with no status rather than a startup panic.
    client: Option<reqwest::Client>,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    targets: Vec<TargetState>,
    tasks: HashMap<String, JoinHandle<()>>,
    next_generation: u64,
}

struct TargetState {
    target: Target,
    /// Bumped whenever the target is reconfigured; a probe from an older generation is discarded.
    generation: u64,
    samples: VecDeque<Sample>,
}

/// The persisted document: one array, so a future version can add siblings without moving `targets`.
#[derive(Serialize, Deserialize)]
pub(crate) struct Persisted {
    pub(crate) targets: Vec<Target>,
}

impl MonitorRegistry {
    /// A registry reading and writing `<data>/monitors.json`, with the production limits.
    pub fn new(data: &Path) -> MonitorRegistry {
        MonitorRegistry::with_limits(data, Limits::default())
    }

    /// A registry with the caller's limits; a test shortens the interval and probe bounds.
    pub fn with_limits(data: &Path, limits: Limits) -> MonitorRegistry {
        let path = data.join(MONITORS_FILE);
        let events = data.join(EVENTS_FILE);
        let targets = match load(&path, limits) {
            LoadOutcome::Loaded(targets) => targets,
            LoadOutcome::Corrupt(reason) => {
                let quarantined = quarantine(&path);
                record_event(
                    &events,
                    json!({
                        "ts_ms": now_ms(),
                        "event": "monitors_quarantined",
                        "path": path.display().to_string(),
                        "quarantined": quarantined
                            .as_ref()
                            .map(|path| path.display().to_string()),
                        "error": reason,
                    }),
                );
                Vec::new()
            }
            LoadOutcome::Unreadable(error) => {
                record_event(
                    &events,
                    json!({
                        "ts_ms": now_ms(),
                        "event": "monitors_load_failed",
                        "path": path.display().to_string(),
                        "error": error.to_string(),
                    }),
                );
                Vec::new()
            }
        };
        let targets = targets
            .into_iter()
            .map(|target| TargetState {
                target,
                generation: 0,
                samples: VecDeque::new(),
            })
            .collect();
        MonitorRegistry {
            path,
            limits,
            client: http_client(limits),
            inner: Mutex::new(Inner {
                targets,
                tasks: HashMap::new(),
                next_generation: 1,
            }),
        }
    }

    /// Start a probe task for every loaded target that does not have one. Idempotent.
    pub fn spawn(self: &Arc<Self>) {
        if tokio::runtime::Handle::try_current().is_err() {
            // A caller outside a runtime (a synchronous unit test, a startup probe) has no task to
            // give the target to; a later call inside the runtime starts them.
            return;
        }
        let pending: Vec<(String, u64, u64)> = {
            let inner = lock(&self.inner);
            inner
                .targets
                .iter()
                .filter(|state| !inner.tasks.contains_key(&state.target.id))
                .map(|state| {
                    (
                        state.target.id.clone(),
                        state.generation,
                        state.target.interval_ms,
                    )
                })
                .collect()
        };
        for (id, generation, interval_ms) in pending {
            let handle = self.spawn_loop(id.clone(), generation, interval_ms);
            lock(&self.inner).tasks.insert(id, handle);
        }
    }

    /// Add a target, persist the list, and start its probe loop.
    ///
    /// Re-adding the same id updates that target's rule and interval and keeps its samples; the
    /// id is the address (or the URL), and the expectation is an attribute of it.
    pub fn add(self: &Arc<Self>, spec: TargetSpec) -> Result<Target, MonitorError> {
        let target = target_from_spec(spec, self.limits)?;
        let (old_handle, generation) = {
            let mut inner = lock(&self.inner);
            let existing = inner
                .targets
                .iter()
                .position(|state| state.target.id == target.id);
            if existing.is_none() && inner.targets.len() >= self.limits.max_targets {
                return Err(MonitorError::TooManyTargets {
                    max: self.limits.max_targets,
                });
            }

            let mut persisted: Vec<Target> = inner
                .targets
                .iter()
                .map(|state| state.target.clone())
                .collect();
            match existing {
                Some(index) => persisted[index] = target.clone(),
                None => persisted.push(target.clone()),
            }
            // The file is the commit point: a refused or failed write leaves both the registry and
            // the persisted list exactly as they were.
            save(&self.path, &persisted).map_err(MonitorError::Io)?;

            let generation = inner.next_generation;
            inner.next_generation = inner.next_generation.saturating_add(1);
            match existing {
                Some(index) => {
                    let state = &mut inner.targets[index];
                    state.target = target.clone();
                    state.generation = generation;
                }
                None => inner.targets.push(TargetState {
                    target: target.clone(),
                    generation,
                    samples: VecDeque::new(),
                }),
            }
            (inner.tasks.remove(&target.id), generation)
        };
        if let Some(handle) = old_handle {
            // Aborting does not wait for an in-flight probe; the generation check in `record`
            // discards its sample if it lands after this update.
            handle.abort();
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            let handle = self.spawn_loop(target.id.clone(), generation, target.interval_ms);
            lock(&self.inner).tasks.insert(target.id.clone(), handle);
        }
        Ok(target)
    }

    /// Remove a target and stop its loop. `false` means it was not being watched.
    pub fn remove(&self, id: &str) -> Result<bool, MonitorError> {
        let handle = {
            let mut inner = lock(&self.inner);
            let Some(index) = inner.targets.iter().position(|state| state.target.id == id) else {
                return Ok(false);
            };
            let mut persisted: Vec<Target> = inner
                .targets
                .iter()
                .map(|state| state.target.clone())
                .collect();
            persisted.remove(index);
            save(&self.path, &persisted).map_err(MonitorError::Io)?;
            inner.targets.remove(index);
            inner.tasks.remove(id)
        };
        if let Some(handle) = handle {
            handle.abort();
        }
        Ok(true)
    }

    /// The watched targets, in the order they were added.
    pub fn list(&self) -> Vec<Target> {
        lock(&self.inner)
            .targets
            .iter()
            .map(|state| state.target.clone())
            .collect()
    }

    /// One target's summary, or `None` when it is not watched.
    pub fn summary(&self, id: &str) -> Option<Summary> {
        let inner = lock(&self.inner);
        inner
            .targets
            .iter()
            .find(|state| state.target.id == id)
            .map(|state| summarize(&state.samples))
    }

    /// Probe one target right now, record the sample and return it.
    pub async fn probe(&self, id: &str) -> Result<Sample, MonitorError> {
        let (target, generation) = {
            let inner = lock(&self.inner);
            inner
                .targets
                .iter()
                .find(|state| state.target.id == id)
                .map(|state| (state.target.clone(), state.generation))
                .ok_or_else(|| MonitorError::UnknownTarget { id: id.to_owned() })?
        };
        let sample = self.probe_target(&target).await;
        self.record(id, generation, sample);
        Ok(sample)
    }

    /// The target as it was when this loop's generation was created, if it still is.
    fn target_for(&self, id: &str, generation: u64) -> Option<Target> {
        let inner = lock(&self.inner);
        inner
            .targets
            .iter()
            .find(|state| state.target.id == id && state.generation == generation)
            .map(|state| state.target.clone())
    }

    /// Record a sample only against the generation it was taken for.
    fn record(&self, id: &str, generation: u64, sample: Sample) {
        let mut inner = lock(&self.inner);
        if let Some(state) = inner
            .targets
            .iter_mut()
            .find(|state| state.target.id == id && state.generation == generation)
        {
            push_sample(&mut state.samples, sample);
        }
    }

    async fn scheduled_probe(&self, id: &str, generation: u64) -> bool {
        let Some(target) = self.target_for(id, generation) else {
            return false;
        };
        let sample = self.probe_target(&target).await;
        self.record(id, generation, sample);
        true
    }

    /// One task per target, on that target's own interval.
    ///
    /// The first tick is immediate (`tokio::time::interval`'s contract), so a fresh watch has a
    /// reading at once; a slow probe that overruns the interval delays the next tick instead of
    /// piling probes up behind it.
    fn spawn_loop(
        self: &Arc<Self>,
        id: String,
        generation: u64,
        interval_ms: u64,
    ) -> JoinHandle<()> {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(interval_ms));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                let Some(registry) = weak.upgrade() else {
                    return;
                };
                if !registry.scheduled_probe(&id, generation).await {
                    return;
                }
            }
        })
    }

    async fn probe_target(&self, target: &Target) -> Sample {
        match target.kind {
            Kind::Tcp => self.probe_tcp(target).await,
            Kind::Http => self.probe_http(target).await,
        }
    }

    async fn probe_tcp(&self, target: &Target) -> Sample {
        let started = Instant::now();
        let connected = tokio::time::timeout(
            Duration::from_millis(self.limits.tcp_timeout_ms),
            TcpStream::connect((target.host.as_str(), target.port)),
        )
        .await;
        let ok = matches!(connected, Ok(Ok(_)));
        Sample {
            ts: now_ms(),
            ok,
            // A latency for a connection that never happened would be a fabricated measurement.
            latency_ms: if ok { Some(elapsed_ms(started)) } else { None },
            status: None,
        }
    }

    async fn probe_http(&self, target: &Target) -> Sample {
        let Some(client) = self.client.as_ref() else {
            return Sample {
                ts: now_ms(),
                ok: false,
                latency_ms: None,
                status: None,
            };
        };
        let started = Instant::now();
        let url = http_url(target);
        let request = async {
            let mut response = client.get(&url).send().await.ok()?;
            let status = response.status().as_u16();
            let expect_ok = match target.expect.as_deref() {
                None => None,
                Some(needle) => {
                    let mut body = Vec::new();
                    while body.len() < HTTP_BODY_CAP {
                        match response.chunk().await {
                            Ok(Some(chunk)) => {
                                let room = HTTP_BODY_CAP - body.len();
                                body.extend_from_slice(&chunk[..chunk.len().min(room)]);
                            }
                            Ok(None) => break,
                            // A read that fails mid-body is judged on the bytes that did arrive;
                            // the marker was either observed in them or it was not.
                            Err(_) => break,
                        }
                    }
                    Some(String::from_utf8_lossy(&body).contains(needle))
                }
            };
            Some((status, expect_ok))
        };

        // The client has its own timeout; this one also bounds the body read and the outer wait,
        // so a target that answers headers and then stalls cannot hold the task.
        match tokio::time::timeout(Duration::from_millis(self.limits.http_timeout_ms), request)
            .await
        {
            Ok(Some((status, expect_ok))) => Sample {
                ts: now_ms(),
                ok: status < 500 && expect_ok.unwrap_or(true),
                latency_ms: Some(elapsed_ms(started)),
                status: Some(status),
            },
            _ => Sample {
                ts: now_ms(),
                ok: false,
                latency_ms: None,
                status: None,
            },
        }
    }
}

impl Drop for MonitorRegistry {
    fn drop(&mut self) {
        let inner = self
            .inner
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (_, handle) in inner.tasks.drain() {
            handle.abort();
        }
    }
}

/// Lock a registry mutex, ignoring poisoning: a panicked probe must not wedge the rest.

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
