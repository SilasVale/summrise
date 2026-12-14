//! The device's one browser registry: Chrome's lazy launch, target ownership and casts.
//!
//! Split out of `capabilities::browser` as a pure move; the parent re-exports
//! `BrowserRegistry` so every existing path keeps working.

use super::*;

/// The device's one browser: Chrome is started by the first tool call that needs it and is killed
/// when the registry is dropped or `browser.shutdown` runs.
///
/// The lock is held for a whole operation, so two calls cannot race the tab cap or interleave on the
/// one browser endpoint. A command is bounded by [`COMMAND_TIMEOUT_MS`], which is the longest a
/// waiting call can be held behind another.
pub struct BrowserRegistry {
    data: PathBuf,
    /// The install root whose `browser/current` pack is preferred over system browsers.
    install: Option<PathBuf>,
    /// The discovered executable, or `None` to discover per launch. The tests name one so their
    /// skip decision is the one the launch uses.
    pub(super) chrome: Option<PathBuf>,
    /// Production may honor `SUMMRISE_BROWSER_VISIBLE`; an explicit test executable is headless-only
    /// so inherited operator environment cannot turn a fixture into a real user-session launch.
    pub(super) allow_user_session: bool,
    /// How long Chrome may take to answer `/json/version`; production uses
    /// [`READINESS_TIMEOUT_MS`], a test can shorten it.
    readiness_timeout_ms: u64,
    pub(super) browser: tokio::sync::Mutex<Option<Browser>>,
    /// Persistent tab ownership. A missing entry is unattributed Machine work, never a guessed
    /// Session; entries are added only after Chrome confirms a successful open.
    pub(super) target_owners: Mutex<HashMap<String, Option<String>>>,
    /// Screencasts by target id. Kept apart from `browser` so a running stream does not hold the
    /// browser's lock while other tools use it.
    casts: std::sync::Mutex<std::collections::HashMap<String, Cast>>,
    /// Set by `shutdown` before the casts are drained, and cleared when a browser is launched, so a
    /// stream cannot start in the window between the drain and the next launch.
    closed: AtomicBool,
    /// The optional Rust browse broker. `off` leaves the legacy path below untouched; `shadow`
    /// warms it and reports health; `on` routes the `browser.*` verbs over its loopback HTTP API.
    /// Held behind an `Arc` so a borrowed handle can outlive one tool call.
    pub(super) broker: Arc<BrokerSupervisor>,
}

/// What a caller needs to read a running stream: the frame slot, the ask counter, and the reader it
/// can watch for a death it did not cause.
type CastSlot = (
    Arc<std::sync::Mutex<Option<CastFrame>>>,
    Arc<AtomicU64>,
    tokio::task::AbortHandle,
);

/// One running screencast: the newest frame, the stop signal, and the task that reads Chrome.
struct Cast {
    latest: Arc<std::sync::Mutex<Option<CastFrame>>>,
    stop: Arc<tokio::sync::Notify>,
    /// When the console last asked for a frame, in Unix milliseconds. The task stops the stream
    /// after [`CAST_IDLE_MS`] without an ask.
    asked_at_ms: Arc<std::sync::atomic::AtomicU64>,
    task: tokio::task::JoinHandle<()>,
}

impl BrowserRegistry {
    /// A registry that launches Chrome from `<data>`'s profile when a tool first needs it.
    pub fn new(data: &Path, install: &Path) -> BrowserRegistry {
        BrowserRegistry {
            data: data.to_owned(),
            install: Some(install.to_owned()),
            chrome: None,
            allow_user_session: true,
            readiness_timeout_ms: READINESS_TIMEOUT_MS,
            browser: tokio::sync::Mutex::new(None),
            target_owners: Mutex::new(HashMap::new()),
            casts: std::sync::Mutex::new(std::collections::HashMap::new()),
            closed: AtomicBool::new(false),
            broker: Arc::new(BrokerSupervisor::from_env(data, install)),
        }
    }

    /// A registry that starts exactly `chrome` and never launches the user's session browser. Tests
    /// pin the executable so inherited `SUMMRISE_CHROME` and `SUMMRISE_BROWSER_VISIBLE` cannot escape
    /// the fixture.
    #[cfg(test)]
    pub(crate) fn with_chrome(data: &Path, chrome: PathBuf) -> BrowserRegistry {
        BrowserRegistry {
            data: data.to_owned(),
            install: None,
            chrome: Some(chrome),
            allow_user_session: false,
            readiness_timeout_ms: READINESS_TIMEOUT_MS,
            browser: tokio::sync::Mutex::new(None),
            target_owners: Mutex::new(HashMap::new()),
            casts: std::sync::Mutex::new(std::collections::HashMap::new()),
            closed: AtomicBool::new(false),
            broker: Arc::new(BrokerSupervisor::off(data)),
        }
    }

    /// The same registry with a short readiness bound, so a test does not wait 30 s.
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn with_chrome_timeout(
        data: &Path,
        chrome: PathBuf,
        readiness_timeout_ms: u64,
    ) -> BrowserRegistry {
        BrowserRegistry {
            data: data.to_owned(),
            install: None,
            chrome: Some(chrome),
            allow_user_session: false,
            readiness_timeout_ms,
            browser: tokio::sync::Mutex::new(None),
            target_owners: Mutex::new(HashMap::new()),
            casts: std::sync::Mutex::new(std::collections::HashMap::new()),
            closed: AtomicBool::new(false),
            broker: Arc::new(BrokerSupervisor::off(data)),
        }
    }

    /// Start Chrome if it is not running; return the live browser.
    async fn browser(&self) -> Result<tokio::sync::MutexGuard<'_, Option<Browser>>, BrowserError> {
        let mut slot = self.browser.lock().await;
        let running = slot.as_mut().map(Browser::alive).unwrap_or(false);
        if !running {
            // A FRESH BROWSER CANNOT BE WATCHED BY THE OLD READERS. Their tabs died with the process
            // that hosted them, so each entry is an 8 MiB last frame plus a task handle that nothing
            // would ever collect; aborting them here is what keeps the table bounded across crashes.
            for (_, cast) in self
                .casts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .drain()
            {
                cast.task.abort();
            }
            // A fresh launch is a new life for streams too.
            self.closed.store(false, Ordering::SeqCst);
            // Drop a crashed browser before replacing it: its Drop waits for the process.
            slot.take();
            *slot = Some(
                Browser::launch(
                    &self.data,
                    self.chrome.as_deref(),
                    self.install.as_deref(),
                    self.readiness_timeout_ms,
                    self.allow_user_session,
                )
                .await?,
            );
        }
        Ok(slot)
    }

    /// Return the already-live browser without ever launching one. `closed` is checked both before
    /// and after the lock so a stale reader released after Stop cannot clear or bypass it.
    async fn browser_existing(
        &self,
    ) -> Result<tokio::sync::MutexGuard<'_, Option<Browser>>, BrowserError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(BrowserError::Stopped);
        }
        let mut slot = self.browser.lock().await;
        if self.closed.load(Ordering::SeqCst) || !slot.as_mut().is_some_and(Browser::alive) {
            return Err(BrowserError::Stopped);
        }
        Ok(slot)
    }

    /// The tabs the browser reports, in Chrome's order. The first call starts Chrome.
    pub async fn list(&self) -> Result<Vec<TargetInfo>, BrowserError> {
        let mut slot = self.browser().await?;
        let browser = slot.as_mut().expect("the registry just made it live");
        Ok(browser
            .targets()
            .await?
            .into_iter()
            .map(TargetInfo::from)
            .collect())
    }

    /// List only a browser that is already live; a panel read never relaunches Chrome.
    pub(crate) async fn list_existing(&self) -> Result<Vec<TargetInfo>, BrowserError> {
        let mut slot = self.browser_existing().await?;
        let browser = slot.as_mut().expect("the registry just found it live");
        Ok(browser
            .targets()
            .await?
            .into_iter()
            .map(TargetInfo::from)
            .collect())
    }

    /// The tabs owned by `session`; `None` is Machine work. Missing ownership is Machine work.
    pub async fn list_for_session(
        &self,
        session: Option<&str>,
    ) -> Result<Vec<TargetInfo>, BrowserError> {
        let targets = self.list_existing().await?;
        Ok(targets
            .into_iter()
            .filter(|target| self.target_allowed(&target.id, session))
            .collect())
    }

    /// Whether `target` is visible to this Session scope. Unknown ownership is Machine work.
    pub fn target_allowed(&self, target: &str, session: Option<&str>) -> bool {
        self.target_owner(target).unwrap_or(None) == session.map(str::to_owned)
    }

    fn target_owner(&self, target: &str) -> Option<Option<String>> {
        self.target_owners
            .lock()
            .expect("the target ownership table")
            .get(target)
            .cloned()
    }

    /// Whether persisted ownership explicitly attributes `target` to this concrete Session.
    /// Missing ownership and Machine-owned targets provide no Session evidence.
    pub(crate) fn target_owned_by(&self, target: &str, session: &str) -> bool {
        self.target_owner(target)
            .is_some_and(|owner| owner.as_deref() == Some(session))
    }

    /// Validate a panel target without touching Chrome for a known ownership mismatch. Unknown
    /// ownership is Machine work; only that case needs the live target list to distinguish mismatch
    /// from a target that has already gone.
    pub(crate) async fn validate_target_for_session(
        &self,
        target: &str,
        session: Option<&str>,
    ) -> Result<(), BrowserError> {
        if let Some(owner) = self.target_owner(target) {
            return if owner.as_deref() == session {
                Ok(())
            } else {
                Err(BrowserError::TargetSessionMismatch)
            };
        }
        let targets = self.list_existing().await?;
        if targets.iter().any(|entry| entry.id == target) {
            if session.is_none() {
                Ok(())
            } else {
                Err(BrowserError::TargetSessionMismatch)
            }
        } else {
            Err(BrowserError::UnknownTarget)
        }
    }

    fn require_target_session(
        &self,
        target: &str,
        session: Option<&str>,
    ) -> Result<(), BrowserError> {
        if self.target_allowed(target, session) {
            Ok(())
        } else {
            Err(BrowserError::TargetSessionMismatch)
        }
    }

    fn require_existing_target_session(
        &self,
        target: &str,
        session: Option<&str>,
    ) -> Result<(), BrowserError> {
        if self.closed.load(Ordering::SeqCst) {
            Err(BrowserError::Stopped)
        } else {
            self.require_target_session(target, session)
        }
    }

    /// Open a tab at `url` and wait for its document to be parsed; returns the target id.
    pub async fn open(&self, url: &str) -> Result<String, BrowserError> {
        self.open_owned(url, None).await
    }

    /// Open a tab and attribute it to `session` only after Chrome confirms the open.
    pub async fn open_owned(
        &self,
        url: &str,
        session: Option<String>,
    ) -> Result<String, BrowserError> {
        let mut slot = self.browser().await?;
        let browser = slot.as_mut().expect("the registry just made it live");
        let target = browser.open(url).await?;
        self.target_owners
            .lock()
            .expect("the target ownership table")
            .insert(target.clone(), session);
        Ok(target)
    }

    /// Navigate an existing page and wait for the new document to be parsed.
    pub async fn navigate(&self, target: &str, url: &str) -> Result<(), BrowserError> {
        let mut slot = self.browser().await?;
        let browser = slot.as_mut().expect("the registry just made it live");
        browser.navigate(target, url).await
    }

    async fn navigate_existing(&self, target: &str, url: &str) -> Result<(), BrowserError> {
        let mut slot = self.browser_existing().await?;
        let browser = slot.as_mut().expect("the registry just found it live");
        browser.navigate(target, url).await
    }

    /// Navigate only an owned target in an already-live browser. Navigation retains ownership.
    pub async fn navigate_for_session(
        &self,
        target: &str,
        url: &str,
        session: Option<&str>,
    ) -> Result<(), BrowserError> {
        self.require_existing_target_session(target, session)?;
        self.navigate_existing(target, url).await
    }

    /// Evaluate `expression` in a page's current document.
    pub async fn eval(&self, target: &str, expression: &str) -> Result<EvalValue, BrowserError> {
        let mut slot = self.browser().await?;
        let browser = slot.as_mut().expect("the registry just made it live");
        browser.eval(target, expression).await
    }

    /// Capture a page as a base64 PNG.
    pub async fn screenshot(&self, target: &str) -> Result<Screenshot, BrowserError> {
        let mut slot = self.browser().await?;
        let browser = slot.as_mut().expect("the registry just made it live");
        browser.screenshot(target).await
    }

    /// Capture only an owned target in an already-live browser.
    pub async fn screenshot_for_session(
        &self,
        target: &str,
        session: Option<&str>,
    ) -> Result<Screenshot, BrowserError> {
        self.require_existing_target_session(target, session)?;
        let mut slot = self.browser_existing().await?;
        let browser = slot.as_mut().expect("the registry just found it live");
        browser.screenshot(target).await
    }

    /// The newest frame of a screencast for `target`, starting one if none is running.
    ///
    /// Chrome pushes frames; this returns the newest one, so the caller's cadence is its own and a
    /// slow reader loses frames instead of falling behind. A stream nobody asks for stops itself
    /// after CAST_IDLE_MS.
    pub async fn cast(&self, target: &str) -> Result<CastFrame, BrowserError> {
        let slot = self.cast_slot(target).await?;
        self.wait_for_cast(slot).await
    }

    async fn wait_for_cast(&self, slot: CastSlot) -> Result<CastFrame, BrowserError> {
        let (latest, asked_at_ms, reader) = slot;
        asked_at_ms.store(now_unix_ms(), Ordering::Relaxed);
        let deadline = Instant::now() + Duration::from_millis(CAST_WAIT_MS);
        loop {
            if let Some(frame) = latest
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
            {
                return Ok(frame);
            }
            // A reader that has already ended will never fill the slot: report that instead of
            // waiting out the bound, which would stall the caller for nothing.
            if reader.is_finished() {
                return Err(BrowserError::WebSocket {
                    message: "the screencast reader stopped before a frame arrived".to_owned(),
                });
            }
            if Instant::now() >= deadline {
                return Err(BrowserError::Timeout {
                    method: "browser.cast",
                    timeout_ms: CAST_WAIT_MS,
                });
            }
            tokio::time::sleep(Duration::from_millis(CAST_POLL_MS)).await;
        }
    }

    /// Read a screencast only for an owned target in an already-live browser.
    pub async fn cast_for_session(
        &self,
        target: &str,
        session: Option<&str>,
    ) -> Result<CastFrame, BrowserError> {
        self.require_existing_target_session(target, session)?;
        let slot = self.cast_slot_existing(target).await?;
        self.wait_for_cast(slot).await
    }

    /// Stop one screencast; `false` when none was running.
    pub async fn cast_stop(&self, target: &str) -> bool {
        let cast = self
            .casts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(target);
        match cast {
            Some(cast) => {
                cast.stop.notify_one();
                let _ = cast.task.await;
                true
            }
            None => false,
        }
    }

    /// The live slot for `target`, starting the reader task when there is none.
    ///
    /// The map is checked before and after the async resolution, and the insert happens under the
    /// same lock as the second check: two concurrent asks for one target must produce ONE reader,
    /// because the loser's `Cast` (and its stop handle) would otherwise be dropped on the floor and
    /// the orphan stream could only be ended by its own idle timer.
    async fn cast_slot(&self, target: &str) -> Result<CastSlot, BrowserError> {
        self.cast_slot_inner(target, false).await
    }

    async fn cast_slot_existing(&self, target: &str) -> Result<CastSlot, BrowserError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(BrowserError::Stopped);
        }
        self.cast_slot_inner(target, true).await
    }

    async fn cast_slot_inner(
        &self,
        target: &str,
        existing_only: bool,
    ) -> Result<CastSlot, BrowserError> {
        if let Some((latest, asked_at_ms, reader)) = self.live_cast(target) {
            return Ok((latest, asked_at_ms, reader));
        }
        // No live stream: resolve the page's endpoint through the browser, then spawn its reader.
        let url = {
            let mut slot = if existing_only {
                self.browser_existing().await?
            } else {
                self.browser().await?
            };
            let browser = slot.as_mut().expect("the registry just found it live");
            browser.page_url(target).await?
        };
        let mut casts = self
            .casts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // A shutdown that ran while the endpoint was resolved wins: no stream starts after it.
        if self.closed.load(Ordering::SeqCst) {
            return Err(if existing_only {
                BrowserError::Stopped
            } else {
                BrowserError::WebSocket {
                    message: "the browser is shutting down".to_owned(),
                }
            });
        }
        if let Some(cast) = casts.get(target) {
            if !cast.task.is_finished() {
                return Ok((
                    cast.latest.clone(),
                    cast.asked_at_ms.clone(),
                    cast.task.abort_handle(),
                ));
            }
        }
        let latest = Arc::new(std::sync::Mutex::new(None));
        let stop = Arc::new(tokio::sync::Notify::new());
        let asked_at_ms = Arc::new(AtomicU64::new(now_unix_ms()));
        let task = tokio::spawn(run_cast(
            url,
            latest.clone(),
            stop.clone(),
            asked_at_ms.clone(),
        ));
        let reader = task.abort_handle();
        casts.insert(
            target.to_owned(),
            Cast {
                latest: latest.clone(),
                stop,
                asked_at_ms: asked_at_ms.clone(),
                task,
            },
        );
        Ok((latest, asked_at_ms, reader))
    }

    /// The live cast for `target`, if its reader has not ended.
    fn live_cast(&self, target: &str) -> Option<CastSlot> {
        let mut casts = self
            .casts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let cast = casts.get(target)?;
        if cast.task.is_finished() {
            // The reader ended on its own: its last frame and its handle have no owner now, and a
            // table that only grows is how a long-running device runs out of memory.
            casts.remove(target);
            return None;
        }
        Some((
            cast.latest.clone(),
            cast.asked_at_ms.clone(),
            cast.task.abort_handle(),
        ))
    }

    /// Stop every screencast, waiting for each reader to finish.
    async fn stop_all_casts(&self) {
        let casts: Vec<Cast> = {
            let mut table = self
                .casts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            table.drain().map(|(_, cast)| cast).collect()
        };
        for cast in casts {
            cast.stop.notify_one();
            let _ = cast.task.await;
        }
    }

    /// Close one page; the browser keeps running (and any other tab stays).
    pub async fn close(&self, target: &str) -> Result<(), BrowserError> {
        self.close_inner(target, false).await
    }

    async fn close_inner(&self, target: &str, existing_only: bool) -> Result<(), BrowserError> {
        let mut slot = if existing_only {
            self.browser_existing().await?
        } else {
            self.browser().await?
        };
        let browser = slot.as_mut().expect("the registry just found it live");
        let closed = browser.close(target).await;
        drop(slot);
        // A closed tab cannot be watched, and its reader would wait on a dead endpoint.
        if closed.is_ok() {
            self.target_owners
                .lock()
                .expect("the target ownership table")
                .remove(target);
            self.cast_stop(target).await;
        }
        closed
    }

    /// Close only an owned target in an already-live browser.
    pub async fn close_for_session(
        &self,
        target: &str,
        session: Option<&str>,
    ) -> Result<(), BrowserError> {
        self.require_existing_target_session(target, session)?;
        self.close_inner(target, true).await
    }

    /// Stop the browser this registry started; returns whether one was running.
    ///
    /// This is not an error when nothing is running: `shutdown` is the action a client takes to be
    /// sure no browser is left, and "already stopped" is that state, not a failure.
    pub async fn shutdown(&self) -> bool {
        self.shutdown_report().await.0
    }

    /// The `browse` object for `GET /api/health`. This never fails the health request: an
    /// unreachable broker is reported as `state: "unavailable"` with the reason in `last_error`.
    pub async fn broker_health(&self) -> BrowseHealth {
        self.broker.health().await
    }

    /// End an MCP work session's broker contexts. This is the single method the transaction/session
    /// end paths call; a device in `off`/`shadow` mode has no broker contexts, so it is a no-op there.
    pub async fn close_broker_session(&self, session: &str) {
        self.broker.close_session(session).await;
    }

    /// Shutdown, and how many page targets were closed before the kill.
    ///
    /// The order is the commitment: every page is closed first (a page releases its own Web Serial
    /// handle on teardown), then the browser and its tree are killed. A kill first would close no
    /// page, which is why the count is what the test asserts.
    pub(super) async fn shutdown_report(&self) -> (bool, usize) {
        // Set before the drain: a stream that resolves its endpoint right now must not start after
        // the table has been emptied.
        self.closed.store(true, Ordering::SeqCst);
        // The streams end before the browser does: their readers hold a connection to it.
        self.stop_all_casts().await;
        let mut slot = self.browser.lock().await;
        let closed = match slot.as_mut() {
            Some(browser) => tokio::time::timeout(
                Duration::from_millis(SHUTDOWN_CLOSE_TIMEOUT_MS),
                browser.close_all_targets(),
            )
            .await
            .unwrap_or(0),
            // Nothing was launched: there is no page this device opened to close.
            None => 0,
        };
        // Taking the browser drops it (killing the tree) while the lock is still held, so a call
        // that arrives during shutdown cannot see a half-shut browser.
        let stopped = slot.take();
        self.target_owners
            .lock()
            .expect("the target ownership table")
            .clear();
        // The broker is a separate child with its own browser tree. Asking it to drain (and then
        // killing it) here is what makes "shutdown on device exit" true in `on`/`shadow` mode too;
        // `Drop` below is the backstop for a process that never ran this orderly path.
        self.broker.shutdown().await;
        (stopped.is_some(), closed)
    }

    /// The running Chrome's pid, for the tests that prove it is reaped.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn pid(&self) -> Option<u32> {
        self.browser.try_lock().ok().and_then(|slot| {
            slot.as_ref()
                .and_then(|browser| browser.child.as_ref().map(|child| child.id()))
        })
    }
}

impl Drop for BrowserRegistry {
    fn drop(&mut self) {
        // `get_mut` needs `&mut self`, so no lock can be held here; dropping the Browser kills and
        // reaps Chrome, including on a device that is shutting down.
        self.browser.get_mut().take();
        self.broker.kill();
    }
}
