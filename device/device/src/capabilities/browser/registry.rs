//! The device's one browser registry: Chrome's lazy launch, target ownership and casts.
//!
//! Split out of `capabilities::browser` as a pure move; the parent re-exports
//! `BrowserRegistry` so every existing path keeps working.

use summrise_core::may_operate_session;

use super::*;

#[cfg(test)]
static FAIL_TASK_CLOSE_TARGET: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Who opened one page target and may act on it: the holder (O9), the task when it was opened
/// under one, and the work session when one was named. `session: None` is Machine work.
///
/// This is the unit `browser.click`/`browser.type` omitted-target resolution and the ownership
/// rule on every page tool read. A target with no entry in the table is legacy Machine work and
/// is treated as the install holder's, never as a guessed session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetOwner {
    /// The holder that owns the page (its credential and caller identity).
    pub holder: Holder,
    /// The task the page was opened under, when one was bound at open time.
    pub task: Option<TaskId>,
    /// The named/carried work session the page was opened under, when one was.
    pub session: Option<String>,
}

/// The caller scope a browser tool acts within: the authenticated holder (O9), the resolved
/// task, and the named/carried work session. `holder: None` is the legacy session-only wrapper
/// (in-process tests and the broker adapter), which keeps its old permissive scope.
#[derive(Clone, Copy)]
pub struct TargetScope<'a> {
    /// The authenticated holder, when the call arrived through the MCP gate.
    pub holder: Option<&'a Holder>,
    /// The task the call is bound to, when one is.
    pub task: Option<&'a TaskId>,
    /// The named or carried work session, when one is.
    pub session: Option<&'a str>,
}

/// Why a page target could not be resolved before any page action ran.
#[derive(Debug)]
pub enum TargetError {
    /// No `target` was given and several page targets belong to the caller's scope.
    Required {
        /// How many page targets the caller may choose between.
        candidates: usize,
    },
    /// No `target` was given and none is open for the caller, or an explicit id names no page.
    Unknown {
        /// Whether the caller named the target explicitly.
        explicit: bool,
    },
    /// The target belongs to another holder or to Machine work the caller cannot reach.
    NotOwned,
    /// The target belongs to another task of the same holder.
    TaskMismatch,
    /// The browser or its target list could not be read.
    Browser(BrowserError),
}

/// Why a window-global `browser.shutdown` is refused for a caller scope: the same ownership and
/// task attribution the direct page tools enforce, applied to every live target and ownership row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShutdownRefusal {
    /// A target or ownership row belongs to another holder (or a client credential the caller
    /// cannot reach).
    NotOwned,
    /// A target or ownership row belongs to another task (or to a task while the caller has none,
    /// or the caller is task-bound while a page has no task).
    TaskMismatch,
}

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
    /// How long `browser.click`/`browser.type` wait for the selector to match and become
    /// actionable; [`ELEMENT_WAIT_MS`] unless a test shortens it.
    element_wait_ms: u64,
    pub(super) browser: tokio::sync::Mutex<Option<Browser>>,
    /// Persistent tab ownership. A missing entry is unattributed Machine work, never a guessed
    /// Session; entries are added only after Chrome confirms a successful open.
    pub(super) target_owners: Mutex<HashMap<String, TargetOwner>>,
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
    Arc<tokio::sync::Notify>,
);

/// The demand on one cast reader: attached observation leases plus in-flight `cast` waits. The
/// reader runs while either is non-zero; the last observer release stops it when no ask is
/// outstanding. Kept as a small value type so the ordering rules are unit-tested without Chrome.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CastRefs {
    observers: usize,
    asks: usize,
}

impl CastRefs {
    pub(crate) fn new(observer: bool, ask: bool) -> Self {
        Self {
            observers: if observer { 1 } else { 0 },
            asks: if ask { 1 } else { 0 },
        }
    }

    pub(crate) fn observe(&mut self) {
        self.observers += 1;
    }

    pub(crate) fn ask(&mut self) {
        self.asks += 1;
    }

    pub(crate) fn drop_ask(&mut self) {
        self.asks = self.asks.saturating_sub(1);
    }

    /// Apply one observer release; `true` when the reader should stop (no observer, no ask).
    pub(crate) fn release_observer(&mut self) -> bool {
        self.observers = self.observers.saturating_sub(1);
        self.idle()
    }

    /// No observer and no in-flight ask: the reader may stop.
    pub(crate) fn idle(&self) -> bool {
        self.observers == 0 && self.asks == 0
    }

    pub(crate) fn observers(&self) -> usize {
        self.observers
    }

    pub(crate) fn asks(&self) -> usize {
        self.asks
    }
}

/// One running screencast: the newest frame, the stop signal, and the task that reads Chrome.
struct Cast {
    latest: Arc<std::sync::Mutex<Option<CastFrame>>>,
    stop: Arc<tokio::sync::Notify>,
    /// Woken whenever the reader stores a new frame for a live observer.
    notify: Arc<tokio::sync::Notify>,
    /// When the console last asked for a frame, in Unix milliseconds. The task stops the stream
    /// after [`CAST_IDLE_MS`] without an ask.
    asked_at_ms: Arc<std::sync::atomic::AtomicU64>,
    /// Who still needs this reader: attached observation leases plus in-flight `cast` waits.
    refs: CastRefs,
    task: tokio::task::JoinHandle<()>,
}

/// Decrements a cast's in-flight ask count when a `cast` call ends, however it ends.
struct CastAsk<'a> {
    registry: &'a BrowserRegistry,
    target: String,
}

impl Drop for CastAsk<'_> {
    fn drop(&mut self) {
        let mut casts = self
            .registry
            .casts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cast) = casts.get_mut(&self.target) {
            cast.refs.drop_ask();
        }
    }
}

/// One observer's view of a running screencast: the newest frame slot, the notify the reader
/// bumps on each new frame, and the idle timestamp the observer refreshes while it watches.
pub(crate) struct CastObservation {
    latest: Arc<std::sync::Mutex<Option<CastFrame>>>,
    asked_at_ms: Arc<AtomicU64>,
    notify: Arc<tokio::sync::Notify>,
}

impl CastObservation {
    /// The newest frame, if Chrome has pushed one since the stream started.
    pub(crate) fn latest(&self) -> Option<CastFrame> {
        self.latest
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Keep the screencast alive while an observer is still attached (the reader stops itself
    /// after [`CAST_IDLE_MS`] without an ask).
    pub(crate) fn keep_alive(&self) {
        self.asked_at_ms.store(now_unix_ms(), Ordering::Relaxed);
    }

    /// Park until the reader stores another frame.
    pub(crate) async fn changed(&self) {
        self.notify.notified().await;
    }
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
            element_wait_ms: ELEMENT_WAIT_MS,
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
            element_wait_ms: ELEMENT_WAIT_MS,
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
            element_wait_ms: ELEMENT_WAIT_MS,
            browser: tokio::sync::Mutex::new(None),
            target_owners: Mutex::new(HashMap::new()),
            casts: std::sync::Mutex::new(std::collections::HashMap::new()),
            closed: AtomicBool::new(false),
            broker: Arc::new(BrokerSupervisor::off(data)),
        }
    }

    /// The same test registry with a short selector wait, so a missing-element test does not wait
    /// the production [`ELEMENT_WAIT_MS`].
    #[cfg(test)]
    pub(crate) fn with_element_wait_ms(mut self, element_wait_ms: u64) -> BrowserRegistry {
        self.element_wait_ms = element_wait_ms;
        self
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

    /// The targets a caller may see: the holder's own pages, plus Machine work for an Owner-side
    /// door ([`may_operate_session`]). A client credential (`page`, `grant`, `token`, `mesh`) never
    /// sees a Machine-owned or another holder's target. The legacy session-only scope (`holder:
    /// None`) keeps the old list-everything shape.
    pub async fn list_for_scope(
        &self,
        scope: &TargetScope<'_>,
    ) -> Result<Vec<TargetInfo>, BrowserError> {
        let targets = self.list().await?;
        Ok(targets
            .into_iter()
            .filter(|target| self.scope_allows_target(scope, &target.id))
            .collect())
    }

    /// Whether `scope` may see `target`: the same holder and task attribution explicit-target
    /// resolution applies (`page_operable_by` + `task_scope_matches`), so the list does not
    /// advertise another holder's or another task's page. A task-bound Owner-side door still sees
    /// Machine/legacy work it may reach by explicit target, while `browser.shutdown` separately
    /// refuses a task-bound caller destroying such work (M1). The legacy session-only scope
    /// (`holder: None`) keeps listing everything.
    pub(crate) fn scope_allows_target(&self, scope: &TargetScope<'_>, target: &str) -> bool {
        let Some(holder) = scope.holder else {
            return true;
        };
        let owner = self.owner_or_machine(target);
        Self::page_operable_by(&owner, holder)
            && Self::task_scope_matches(&owner, scope.task, holder)
    }

    /// Whether `target` is visible to this Session scope. Unknown ownership is Machine work.
    pub fn target_allowed(&self, target: &str, session: Option<&str>) -> bool {
        match self.target_owner(target) {
            Some(owner) => owner.session.as_deref() == session,
            None => session.is_none(),
        }
    }

    fn target_owner(&self, target: &str) -> Option<TargetOwner> {
        self.target_owners
            .lock()
            .expect("the target ownership table")
            .get(target)
            .cloned()
    }

    /// The current owner of a page target, when it has an ownership row (a known page).
    pub(crate) fn owner_of(&self, target: &str) -> Option<TargetOwner> {
        self.target_owner(target)
    }

    /// Transfer a known page target to `to` (keeping or assigning `task`): the operator's
    /// take-over takes the task's pages from the AI holder so AI and legacy-txn calls are refused
    /// (`session_not_owned`), and handback returns them to the AI holder. Answers `false` when
    /// the target has no ownership row (already closed / never attributed): nothing changes.
    pub(crate) fn transfer_owner(&self, target: &str, to: &Holder, task: Option<&TaskId>) -> bool {
        let mut owners = self
            .target_owners
            .lock()
            .expect("the target ownership table");
        let Some(owner) = owners.get_mut(target) else {
            return false;
        };
        owner.holder = to.clone();
        if let Some(task) = task {
            owner.task = Some(task.clone());
        }
        true
    }

    /// Test seam: seed an ownership row for a page target without launching a browser, so the
    /// operator transfer rules can be exercised without Chrome.
    #[cfg(test)]
    pub(crate) fn test_seed_owner(
        &self,
        target: &str,
        holder: Holder,
        task: Option<TaskId>,
        session: Option<String>,
    ) {
        self.target_owners
            .lock()
            .expect("the target ownership table")
            .insert(
                target.to_owned(),
                TargetOwner {
                    holder,
                    task,
                    session,
                },
            );
    }

    /// A target with no ownership row is legacy Machine work: the install holder's, never a
    /// guessed session. That is the same fact [`Self::target_allowed`] has always read.
    fn owner_or_machine(&self, target: &str) -> TargetOwner {
        self.target_owner(target).unwrap_or_else(|| TargetOwner {
            holder: Holder::install(),
            task: None,
            session: None,
        })
    }

    /// Whether `holder` may act on a page owned by `owner`. The local AI (`install`) never drives
    /// a page the operator holds (`panel`), even though both are owner-side doors under the local
    /// session rule: takeover and partial handback keep operator-held pages out of AI reach.
    fn page_operable_by(owner: &TargetOwner, holder: &Holder) -> bool {
        if owner.holder == Holder::panel() && *holder == Holder::install() {
            return false;
        }
        may_operate_session(&owner.holder, holder)
    }

    /// The operator's own doors (local page, legacy console): they may continue a task's pages
    /// without naming the task, while the local AI (`install`) must name the task it works on.
    fn operator_door(holder: &Holder) -> bool {
        matches!(
            holder.kind,
            summrise_core::HolderKind::Panel | summrise_core::HolderKind::Console
        )
    }

    /// B1: strict task attribution for explicit targets. A task-owned page is reachable only by
    /// a caller bound to that same task; the local AI without a task (e.g. a legacy `txn.begin`
    /// call) is refused (`task_session_mismatch`), so a partial takeover's unselected pages stay
    /// out of reach. The operator's own doors may still continue a task's pages without naming it.
    fn task_scope_matches(
        owner: &TargetOwner,
        scope_task: Option<&TaskId>,
        holder: &Holder,
    ) -> bool {
        match (&owner.task, scope_task) {
            (Some(owner_task), Some(caller_task)) => owner_task == caller_task,
            (Some(_), None) => Self::operator_door(holder),
            _ => true,
        }
    }

    /// Whether persisted ownership explicitly attributes `target` to this concrete Session.
    /// Missing ownership and Machine-owned targets provide no Session evidence.
    pub(crate) fn target_owned_by(&self, target: &str, session: &str) -> bool {
        self.target_owner(target)
            .is_some_and(|owner| owner.session.as_deref() == Some(session))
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
            return if owner.session.as_deref() == session {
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
        self.open_attributed(url, session, Holder::panel(), None)
            .await
    }

    /// Open a tab and record who owns it (the O9 holder, the bound task and the work session) only
    /// after Chrome confirms the open. A failed open records nothing.
    pub async fn open_attributed(
        &self,
        url: &str,
        session: Option<String>,
        holder: Holder,
        task: Option<TaskId>,
    ) -> Result<String, BrowserError> {
        let mut slot = self.browser().await?;
        let browser = slot.as_mut().expect("the registry just made it live");
        let target = browser.open(url).await?;
        self.target_owners
            .lock()
            .expect("the target ownership table")
            .insert(
                target.clone(),
                TargetOwner {
                    holder,
                    task,
                    session,
                },
            );
        Ok(target)
    }

    /// Resolve the target a page tool acts on, and enforce its ownership.
    ///
    /// An explicit id must be reachable by the caller's holder, and must not belong to another task
    /// of the same holder (`session_not_owned` / `task_session_mismatch`). An omitted id (only
    /// `browser.click`/`browser.type` allow it) resolves only when exactly one live page target
    /// belongs to the caller: the caller's task when it is bound to one, otherwise its holder and
    /// session scope. None answers `target_unknown`; several answer `target_required`.
    pub async fn resolve_target(
        &self,
        scope: &TargetScope<'_>,
        explicit: Option<&str>,
    ) -> Result<String, TargetError> {
        if let Some(target) = explicit {
            let owner = self.owner_or_machine(target);
            if let Some(holder) = scope.holder {
                if !Self::page_operable_by(&owner, holder) {
                    return Err(TargetError::NotOwned);
                }
                if !Self::task_scope_matches(&owner, scope.task, holder) {
                    return Err(TargetError::TaskMismatch);
                }
            }
            return Ok(target.to_owned());
        }

        let targets = match self.list_existing().await {
            Ok(targets) => targets,
            Err(BrowserError::Stopped) => return Err(TargetError::Unknown { explicit: false }),
            Err(error) => return Err(TargetError::Browser(error)),
        };
        let candidates: Vec<String> = targets
            .into_iter()
            .filter(|target| target.kind == "page")
            .filter(|target| self.target_in_scope(&target.id, scope))
            .map(|target| target.id)
            .collect();
        match candidates.len() {
            0 => Err(TargetError::Unknown { explicit: false }),
            1 => Ok(candidates.into_iter().next().expect("one candidate")),
            count => Err(TargetError::Required { candidates: count }),
        }
    }

    /// Whether an omitted-target call would select this page: the holder may operate it, and the
    /// task/session attribution matches the caller's scope. A task-bound call selects only pages
    /// opened under that task; a non-task call selects only pages of its own session scope.
    fn target_in_scope(&self, target: &str, scope: &TargetScope<'_>) -> bool {
        let owner = self.owner_or_machine(target);
        let Some(holder) = scope.holder else {
            return true;
        };
        if !Self::page_operable_by(&owner, holder) {
            return false;
        }
        if owner.task.is_some() || scope.task.is_some() {
            owner.task.as_ref() == scope.task
        } else {
            owner.session.as_deref() == scope.session
        }
    }

    /// Click the first element matching `selector` in one owned page tab.
    pub async fn click_target(
        &self,
        target: &str,
        selector: &str,
        button: MouseButton,
    ) -> Result<ClickReceipt, BrowserError> {
        let mut slot = self.browser().await?;
        let browser = slot.as_mut().expect("the registry just made it live");
        let (x, y) = browser
            .click(target, selector, button, self.element_wait_ms)
            .await?;
        Ok(ClickReceipt {
            target: target.to_owned(),
            selector: selector.to_owned(),
            button,
            x,
            y,
        })
    }

    /// Focus the first element matching `selector` in one owned page tab, replace its selected
    /// content with `text`, and optionally submit with Enter.
    pub async fn type_target(
        &self,
        target: &str,
        selector: &str,
        text: &str,
        submit: bool,
    ) -> Result<TypeReceipt, BrowserError> {
        let mut slot = self.browser().await?;
        let browser = slot.as_mut().expect("the registry just made it live");
        browser
            .type_text(target, selector, text, submit, self.element_wait_ms)
            .await?;
        Ok(TypeReceipt {
            target: target.to_owned(),
            selector: selector.to_owned(),
            submit,
        })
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
        let _ask = CastAsk {
            registry: self,
            target: target.to_owned(),
        };
        self.wait_for_cast(slot).await
    }

    async fn wait_for_cast(&self, slot: CastSlot) -> Result<CastFrame, BrowserError> {
        let (latest, asked_at_ms, reader, notify) = slot;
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
            let remaining = deadline.saturating_duration_since(Instant::now());
            tokio::select! {
                _ = notify.notified() => {}
                _ = tokio::time::sleep(remaining) => {}
            }
        }
    }

    /// Start (or join) the screencast for an existing page and hand the observer its frame slot
    /// and wake notify. Never launches a browser or opens a page: an absent browser or unknown
    /// target is refused. The first observer starts the stream; every observer holds one lease
    /// and releases it with [`Self::cast_remove_observer`], which stops the reader only when the
    /// last observer is gone and no `cast` ask is in flight. An explicit [`Self::cast_stop`]
    /// (page closed, panel stop, shutdown) still stops the stream for everyone.
    pub(crate) async fn begin_observe_cast(
        &self,
        target: &str,
    ) -> Result<CastObservation, BrowserError> {
        let (latest, asked_at_ms, reader, notify) =
            self.cast_slot_inner(target, true, false, true).await?;
        drop(reader);
        Ok(CastObservation {
            latest,
            asked_at_ms,
            notify,
        })
    }

    /// Release one observer lease (`begin_observe_cast`). The reader stops only when this was the
    /// last observer and no `cast`/`cast_for_session` ask is in flight; another observer's stream
    /// and an in-flight `browser.cast` are left running.
    pub(crate) async fn cast_remove_observer(&self, target: &str) {
        let stopped = {
            let mut casts = self
                .casts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(cast) = casts.get_mut(target) else {
                return;
            };
            if cast.refs.release_observer() {
                casts.remove(target)
            } else {
                None
            }
        };
        if let Some(cast) = stopped {
            cast.stop.notify_one();
            let _ = cast.task.await;
        }
    }

    /// One existing-page screenshot for an observer's first frame: only an already-live browser
    /// and an existing target; never launches or opens anything.
    pub(crate) async fn observe_screenshot(
        &self,
        target: &str,
    ) -> Result<Screenshot, BrowserError> {
        let mut slot = self.browser_existing().await?;
        let browser = slot.as_mut().expect("the registry just found it live");
        browser.screenshot(target).await
    }

    /// Read a screencast only for an owned target in an already-live browser.
    pub async fn cast_for_session(
        &self,
        target: &str,
        session: Option<&str>,
    ) -> Result<CastFrame, BrowserError> {
        self.require_existing_target_session(target, session)?;
        let slot = self.cast_slot_existing(target).await?;
        let _ask = CastAsk {
            registry: self,
            target: target.to_owned(),
        };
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
        self.cast_slot_inner(target, false, true, false).await
    }

    async fn cast_slot_existing(&self, target: &str) -> Result<CastSlot, BrowserError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(BrowserError::Stopped);
        }
        self.cast_slot_inner(target, true, true, false).await
    }

    async fn cast_slot_inner(
        &self,
        target: &str,
        existing_only: bool,
        ask: bool,
        observer: bool,
    ) -> Result<CastSlot, BrowserError> {
        // Fast path: a live reader for this target, counted under the same lock that may remove it.
        {
            let mut casts = self
                .casts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(cast) = casts.get_mut(target) {
                if cast.task.is_finished() {
                    // The reader ended on its own: its last frame and its handle have no owner
                    // now, and a table that only grows is how a long-running device runs out of
                    // memory.
                    casts.remove(target);
                } else {
                    if ask {
                        cast.refs.ask();
                    }
                    if observer {
                        cast.refs.observe();
                    }
                    return Ok((
                        cast.latest.clone(),
                        cast.asked_at_ms.clone(),
                        cast.task.abort_handle(),
                        cast.notify.clone(),
                    ));
                }
            }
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
        if casts
            .get(target)
            .is_some_and(|cast| !cast.task.is_finished())
        {
            let cast = casts.get_mut(target).expect("the entry was just observed");
            if ask {
                cast.refs.ask();
            }
            if observer {
                cast.refs.observe();
            }
            return Ok((
                cast.latest.clone(),
                cast.asked_at_ms.clone(),
                cast.task.abort_handle(),
                cast.notify.clone(),
            ));
        }
        let latest = Arc::new(std::sync::Mutex::new(None));
        let stop = Arc::new(tokio::sync::Notify::new());
        let notify = Arc::new(tokio::sync::Notify::new());
        let asked_at_ms = Arc::new(AtomicU64::new(now_unix_ms()));
        let task = tokio::spawn(run_cast(
            url,
            latest.clone(),
            stop.clone(),
            asked_at_ms.clone(),
            notify.clone(),
        ));
        let reader = task.abort_handle();
        casts.insert(
            target.to_owned(),
            Cast {
                latest: latest.clone(),
                stop,
                notify: notify.clone(),
                asked_at_ms: asked_at_ms.clone(),
                refs: CastRefs::new(observer, ask),
                task,
            },
        );
        Ok((latest, asked_at_ms, reader, notify))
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

    /// Close one page for a task ending: only an already-live browser is asked, never a new
    /// launch. `Ok(true)` means the page was live and Chrome confirmed the close; `Ok(false)`
    /// means no browser was live or the target was already gone. An `Err` is a live browser that
    /// did not confirm the close: the page may still be open, so its ownership row is kept.
    pub(crate) async fn close_for_task_end(&self, target: &str) -> Result<bool, BrowserError> {
        #[cfg(test)]
        {
            let mut failed = FAIL_TASK_CLOSE_TARGET
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if failed.as_deref() == Some(target) {
                *failed = None;
                return Err(BrowserError::Protocol {
                    method: "Target.closeTarget",
                    message: "injected task-end close failure".to_owned(),
                });
            }
        }
        let closed = match self.browser_existing().await {
            Ok(mut slot) => {
                let browser = slot.as_mut().expect("the registry just found it live");
                match browser.close(target).await {
                    Ok(()) => Ok(true),
                    Err(BrowserError::UnknownTarget) => Ok(false),
                    Err(error) => Err(error),
                }
            }
            Err(BrowserError::Stopped) => Ok(false),
            Err(error) => Err(error),
        };
        if closed.is_ok() {
            self.forget_target(target).await;
        }
        closed
    }

    /// Drop ownership and any screencast for a page that is gone.
    async fn forget_target(&self, target: &str) {
        self.target_owners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(target);
        self.cast_stop(target).await;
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

    /// B2/M1: why one ownership row blocks `browser.shutdown` for `scope`, if it does.
    ///
    /// Shutdown is window-global and destroys every page, so every live target and every
    /// ownership row must pass the same checks as a direct page action: holder operability, then
    /// strict task attribution. A task-owned page is reachable only by that exact task; the
    /// operator's own doors may continue a task's pages; a task-bound caller may not destroy a
    /// page outside its task (another task's page, or a task-less/machine page); and a task-less
    /// legacy AI is refused as soon as any task-owned page or row exists. This closes the B1/B2
    /// bypass where handover left an unselected page AI-owned (or the operator closed its page)
    /// and window-global shutdown still destroyed it.
    fn shutdown_refusal_for(
        owner: &TargetOwner,
        scope: &TargetScope<'_>,
    ) -> Option<ShutdownRefusal> {
        let Some(holder) = scope.holder else {
            return None;
        };
        if !Self::page_operable_by(owner, holder) {
            return Some(ShutdownRefusal::NotOwned);
        }
        if Self::operator_door(holder) {
            return if Self::task_scope_matches(owner, scope.task, holder) {
                None
            } else {
                Some(ShutdownRefusal::TaskMismatch)
            };
        }
        if owner.task.as_ref() == scope.task {
            None
        } else {
            Some(ShutdownRefusal::TaskMismatch)
        }
    }

    /// The first reason `browser.shutdown` is refused for `scope`, or `None` when every live page
    /// and ownership row is the caller's to destroy. A failed target listing fails closed.
    /// `scope.holder == None` is the legacy in-process entry point (no authenticated holder) and
    /// keeps its permissive behaviour; every MCP call carries a holder.
    pub async fn shutdown_refusal(&self, scope: &TargetScope<'_>) -> Option<ShutdownRefusal> {
        let targets = match self.list_existing().await {
            Ok(targets) => targets,
            // No live browser: there is no page to close; ownership rows, if any, are still
            // checked below so stale rows keep the AI's shutdown refused.
            Err(BrowserError::Stopped) => Vec::new(),
            Err(_) => return Some(ShutdownRefusal::NotOwned),
        };
        let rows: Vec<TargetOwner> = self
            .target_owners
            .lock()
            .expect("the target ownership table")
            .values()
            .cloned()
            .collect();
        // Holder refusal wins over task attribution (deterministic code regardless of row
        // order): a page the caller may not operate at all is `session_not_owned`; when every
        // page is holder-operable but some belong to another task, it is `task_session_mismatch`.
        let mut candidates: Vec<TargetOwner> = targets
            .iter()
            .map(|target| self.owner_or_machine(&target.id))
            .collect();
        candidates.extend(rows);
        let mut mismatch = false;
        for owner in &candidates {
            match Self::shutdown_refusal_for(owner, scope) {
                Some(ShutdownRefusal::NotOwned) => return Some(ShutdownRefusal::NotOwned),
                Some(ShutdownRefusal::TaskMismatch) => mismatch = true,
                None => {}
            }
        }
        mismatch.then_some(ShutdownRefusal::TaskMismatch)
    }

    /// Test seam: drop one ownership row as if the operator's page had been closed, without a
    /// live Chrome.
    #[cfg(test)]
    pub(crate) fn test_remove_owner(&self, target: &str) {
        self.target_owners
            .lock()
            .expect("the target ownership table")
            .remove(target);
    }

    /// Test seam: make the next `close_for_task_end` for `target` fail like a live browser that
    /// refuses the CDP close, so the honest failure report can be exercised without Chrome.
    #[cfg(test)]
    pub(crate) fn test_fail_next_task_close(&self, target: &str) {
        *FAIL_TASK_CLOSE_TARGET
            .lock()
            .expect("the task-close failure seam") = Some(target.to_owned());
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
