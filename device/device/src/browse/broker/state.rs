//! Broker state: the managed Chrome process and the shared `Inner` state machine.
//!
//! Extracted from `broker.rs`; the parent imports `Inner`, so the handlers, the
//! supervisor and the lifecycle path reach it by the same name.

use super::*;

/// The browser process and the guard that kills its whole tree on drop.
pub(super) struct ChromeProcess {
    pub(super) child: Child,
    pub(super) guard: crate::winsys::ProcessGuard,
    pub(super) profile: PathBuf,
}

impl Drop for ChromeProcess {
    fn drop(&mut self) {
        self.guard.terminate(&mut self.child);
        let _ = fs::remove_dir_all(&self.profile);
    }
}

/// Everything the HTTP handlers and the lifecycle supervisor share.
pub(super) struct Inner {
    pub(super) lifecycle: Lifecycle,
    pub(super) started_at_ms: u64,
    pub(super) hard_deadline: Instant,
    pub(super) idle_deadline: Option<Instant>,
    pub(super) chrome: Option<ChromeProcess>,
    pub(super) cdp: Option<CdpClient>,
    /// A debugger endpoint supplied by a test double, or discovered from DevToolsActivePort.
    pub(super) endpoint: Option<String>,
    pub(super) sessions: VecDeque<Session>,
    /// One-off `/read` pages share the same context ceiling as long-lived sessions.
    pub(super) oneoff: usize,
    pub(super) inflight: usize,
    pub(super) last_error: Option<Value>,
    pub(super) crash_retries: u8,
    pub(super) data: PathBuf,
    pub(super) install: PathBuf,
    pub(super) next_session: u64,
}

impl Inner {
    pub(super) fn new(data: PathBuf, install: PathBuf) -> Self {
        let now = Instant::now();
        Self {
            lifecycle: Lifecycle::Starting,
            started_at_ms: now_ms(),
            hard_deadline: now + HARD_LIFETIME,
            idle_deadline: None,
            chrome: None,
            cdp: None,
            endpoint: None,
            sessions: VecDeque::new(),
            oneoff: 0,
            inflight: 0,
            last_error: None,
            crash_retries: 0,
            data,
            install,
            next_session: 0,
        }
    }

    /// No open context and no in-flight one-off operation: idle can start counting.
    pub(super) fn idle(&self) -> bool {
        self.sessions.is_empty() && self.oneoff == 0 && self.inflight == 0
    }

    /// Browser contexts in use, including a one-off read that has not yet been disposed.
    pub(super) fn contexts_in_use(&self) -> usize {
        self.sessions.len() + self.oneoff
    }

    /// Begin one tool call. The first call after startup moves `starting`/`ready` to `serving`.
    pub(super) fn acquire(&mut self) {
        self.inflight += 1;
        self.idle_deadline = None;
        if matches!(
            self.lifecycle,
            Lifecycle::Starting | Lifecycle::Ready | Lifecycle::Idle
        ) {
            self.lifecycle = Lifecycle::Serving;
        }
    }

    /// End one tool call. The last reference starts the 60 s idle clock.
    pub(super) fn release(&mut self) {
        self.inflight = self.inflight.saturating_sub(1);
        self.settle_idle();
    }

    /// Called after a session close as well as after a one-off call; both release a reference.
    pub(super) fn settle_idle(&mut self) {
        if self.idle() && matches!(self.lifecycle, Lifecycle::Serving | Lifecycle::Ready) {
            self.lifecycle = Lifecycle::Idle;
            self.idle_deadline = Some(Instant::now() + IDLE_TIMEOUT);
        }
    }

    pub(super) fn fail(&mut self, code: &'static str, message: impl Into<String>) {
        self.last_error = Some(scrub_value(&json!({
            "code": code,
            "message": message.into(),
        })));
        self.lifecycle = Lifecycle::Failed;
        self.cdp = None;
        self.chrome = None;
    }

    /// Kill the browser and move to `stopped`. Idempotent, and safe from the supervisor.
    pub(super) fn begin_drain(&mut self, reason: &str) {
        if matches!(self.lifecycle, Lifecycle::Stopped | Lifecycle::Failed) {
            return;
        }
        self.lifecycle = Lifecycle::Draining;
        self.cdp = None;
        self.chrome = None;
        self.last_error = Some(scrub_value(&json!({ "reason": reason })));
        self.lifecycle = Lifecycle::Stopped;
    }

    fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|session| session.id == id)
    }

    /// The boot token authenticates the socket; a session additionally needs the capability
    /// returned at open. Both a missing capability and a foreign session look like "no such
    /// session", so a caller cannot enumerate ids through different status codes.
    pub(super) fn authorized_session(&self, id: &str, caller: &Caller) -> Option<&Session> {
        let session = self.session(id)?;
        if !secret_eq(caller.capability.as_deref(), &session.capability) {
            return None;
        }
        if caller.owner.is_some()
            && !secret_eq(
                caller.owner.as_deref(),
                session.owner.as_deref().unwrap_or(""),
            )
        {
            return None;
        }
        Some(session)
    }

    /// Start Chrome on the first real call. A pre-set `endpoint` (test double) skips the spawn.
    pub(super) async fn ensure_chrome(&mut self) -> ApiResult<()> {
        if self.cdp.is_some() {
            if self.lifecycle == Lifecycle::Starting {
                self.lifecycle = Lifecycle::Ready;
            }
            return Ok(());
        }
        if self.lifecycle == Lifecycle::Failed {
            return Err(ApiError::unavailable(
                "browser_crashed",
                "the browser failed twice in this process",
            ));
        }

        self.lifecycle = Lifecycle::Starting;
        self.last_error = None;
        let endpoint = match self.endpoint.clone() {
            Some(endpoint) => endpoint,
            None => self.spawn_chrome().await?,
        };
        let connect_timeout = Duration::from_millis(CHROME_READY_MS);
        let client = CdpClient::connect(&endpoint, connect_timeout)
            .await
            .map_err(|error| {
                self.fail("browser_crashed", error.to_string());
                ApiError::from(error)
            })?;
        self.cdp = Some(client);
        self.lifecycle = Lifecycle::Ready;
        Ok(())
    }

    async fn spawn_chrome(&mut self) -> ApiResult<String> {
        let install = self.install.clone();
        let executable = resolve_chrome(&install)?;
        let port = free_port()
            .map_err(|error| ApiError::unavailable("browser_launch_failed", error.to_string()))?;
        self.next_session += 1;
        let profile = self.data.join("browse").join(format!(
            "profile-{}-{}",
            std::process::id(),
            self.next_session
        ));
        fs::create_dir_all(&profile)
            .map_err(|error| ApiError::unavailable("browser_launch_failed", error.to_string()))?;
        let log = profile.join("chrome.stderr");
        let args = chrome_args(&executable, port, &profile);
        let (child, guard) = crate::winsys::spawn_limited(&executable, &args, &self.data, &log)
            .map_err(|error| {
                let _ = fs::remove_dir_all(&profile);
                // No unmeasured browser: if the OS memory ceiling cannot be installed, serve a
                // 503 rather than quietly degrading to an unbounded tree.
                if crate::winsys::is_memory_limit_error(&error) {
                    ApiError::unavailable(
                        "browser_memory_limit",
                        "the browser memory limit could not be enforced",
                    )
                } else {
                    ApiError::unavailable("browser_launch_failed", error.to_string())
                }
            })?;
        self.chrome = Some(ChromeProcess {
            child,
            guard,
            profile,
        });
        wait_for_endpoint(port, Duration::from_millis(CHROME_READY_MS)).await
    }
}
