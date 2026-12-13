//! The registry lifecycle: construction and attachment, session creation, goal and holder
//! attribution, close with its transaction cleanup, listing, the idle sweeper and startup
//! reconciliation.
//!
//! Split out of `capabilities::terminal` as a pure move. The parent keeps the struct, the
//! write/read paths and the per-backend spawns that `create` here calls.

use super::*;

impl PtyRegistry {
    /// A registry writing session rows through `store`, serialized by `state_lock`, with `limits`.
    ///
    /// The production caller passes [`Limits::default`]; an in-process test can shorten the write
    /// bound without changing the wire.
    pub fn new(
        store: Store,
        state_lock: Arc<tokio::sync::Mutex<()>>,
        limits: Limits,
    ) -> PtyRegistry {
        PtyRegistry::with_clock(store, state_lock, system_clock(), limits)
    }

    /// The testable constructor: the clock and every cap are arguments.
    pub(crate) fn with_clock(
        store: Store,
        state_lock: Arc<tokio::sync::Mutex<()>>,
        clock: Clock,
        limits: Limits,
    ) -> PtyRegistry {
        PtyRegistry {
            known_hosts: ssh::KnownHosts::at(store.data_dir()),
            sessions: Mutex::new(HashMap::new()),
            serial_ports: Arc::new(Mutex::new(HashMap::new())),
            next_number: AtomicU64::new(1),
            store,
            state_lock,
            clock,
            limits,
            bus: OnceLock::new(),
            txn_cleanup: OnceLock::new(),
            browser_cleanup: OnceLock::new(),
        }
    }

    /// Attach the process's transaction registry and audit log. The first attach wins.
    pub(crate) fn attach_txn_cleanup(&self, txns: Arc<TxnRegistry>, audit: Arc<Audit>) {
        let _ = self.txn_cleanup.set(Arc::new(TxnCleanup { txns, audit }));
    }

    /// Attach the process's browser registry so closing a terminal session also releases the broker
    /// contexts that session owns. The first attach wins; the weak reference owns no browser.
    pub(crate) fn attach_browser_cleanup(
        &self,
        browser: Arc<crate::capabilities::browser::BrowserRegistry>,
    ) {
        let _ = self.browser_cleanup.set(Arc::downgrade(&browser));
    }

    /// Attach the process's event bus. The first attach wins; a second is ignored.
    pub fn attach_bus(&self, bus: Arc<summrise_bus::Bus>) {
        let _ = self.bus.set(bus);
    }

    /// Publish one event when a bus is attached. The journal's failure is not the call's failure:
    /// a session that opened is open even when its record could not be written.
    fn publish(&self, kind: &str, payload: serde_json::Value) {
        if let Some(bus) = self.bus.get() {
            let _ = bus.publish(kind, payload);
        }
    }

    /// Whether `lock` is the lock this registry serializes state rows with.
    ///
    /// Test-only: the MCP server must hand the registry the audit log's lock, and a test names that
    /// invariant rather than trusting a call site.
    #[cfg(test)]
    pub(crate) fn shares_state_lock(&self, lock: &Arc<tokio::sync::Mutex<()>>) -> bool {
        Arc::ptr_eq(&self.state_lock, lock)
    }

    /// Start the idle sweeper and the one startup reconciliation.
    ///
    /// The task holds only a weak reference, so dropping the registry ends the task at its next tick
    /// instead of keeping the device (and its children) alive. A registry built outside a Tokio
    /// runtime gets no sweeper; the tests drive `sweep_idle` themselves.
    pub fn spawn_sweeper(self: &Arc<Self>) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            eprintln!(
                "summrise-device: no Tokio runtime; the terminal sweeper is not running in this process"
            );
            return;
        };
        let weak = Arc::downgrade(self);
        handle.spawn(async move {
            // A previous process may have left rows behind. Reconcile before the first sweep so a
            // reader of /api/state sees live sessions, not a dead run's.
            if let Some(registry) = weak.upgrade() {
                registry.reconcile_state().await;
            }
            let mut ticker = tokio::time::interval(Duration::from_millis(SWEEP_INTERVAL_MS));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                let Some(registry) = weak.upgrade() else {
                    break;
                };
                registry.sweep_idle().await;
            }
        });
    }

    /// Start a session for `target`, record it in the state document and return its id.
    ///
    /// The caller resolves the kind with [`Kind::parse`] while building the target, so a kind this
    /// build cannot create never reaches this method. The cap is
    /// checked before anything is opened and again before the session is published. The state row
    /// is written before the session is published to the registry: if the document cannot be
    /// updated the session is dropped (killing a PTY's child, closing an SSH connection) and the
    /// create fails, so a live session can never be invisible to `/api/state`.
    ///
    /// `holder` is the door the call arrived through, and `goal` the optional sentence its creator
    /// declared. The goal is validated **before** anything is opened, so a text that is not one
    /// sentence cannot leave a shell running; its author is `holder`, never a string the caller
    /// supplied separately.
    ///
    /// The SSH connect is awaited before the audit/state lock is taken: a handshake that takes
    /// seconds must not stop the audit log, and the second cap check keeps a concurrent create
    /// from pushing the registry past its limit.
    pub async fn create(
        &self,
        holder: Holder,
        goal: Option<&str>,
        target: CreateTarget<'_>,
        rows: u16,
        cols: u16,
    ) -> Result<SessionId, PtyError> {
        validate_size(rows, cols)?;
        let goal = match goal {
            Some(text) => Some(
                Goal::new(text, holder.clone(), (self.clock)() as i64).map_err(PtyError::Goal)?,
            ),
            None => None,
        };
        if lock(&self.sessions).len() >= self.limits.max_sessions {
            return Err(PtyError::TooManySessions {
                max: self.limits.max_sessions,
            });
        }

        let kind = target.kind();
        let session = match target {
            CreateTarget::Pty { shell } => {
                self.spawn_pty(&resolve_shell(shell), rows, cols, &holder, goal.as_ref())?
            }
            CreateTarget::Ssh(target) => {
                self.spawn_ssh(&target, rows, cols, &holder, goal.as_ref())
                    .await?
            }
            CreateTarget::Serial(target) => {
                self.spawn_serial(&target, rows, cols, &holder, goal.as_ref())
                    .await?
            }
        };
        let id = session.id.clone();

        let _state = self.state_lock.lock().await;
        let mut sessions = lock(&self.sessions);
        if sessions.len() >= self.limits.max_sessions {
            drop(sessions);
            drop(_state);
            drop(session);
            return Err(PtyError::TooManySessions {
                max: self.limits.max_sessions,
            });
        }
        let row = SessionRow {
            id: id.as_str().to_owned(),
            kind: SessionKind::from(kind),
            state: SessionState::Attached,
        };
        // A failed save returns through `?`, dropping the not-yet-published session instead of
        // leaving a live one the state document does not know about.
        self.append_row(&row)?;
        sessions.insert(id.clone(), session);
        drop(sessions);
        self.publish(
            "session.opened",
            serde_json::json!({ "id": id.as_str(), "kind": kind.as_str() }),
        );

        Ok(id)
    }

    /// Set a session's goal to `text`, or clear it when `text` is `None`.
    ///
    /// `by` is the door the call arrived through: it is the goal's author, and it decides who may
    /// write. Only the holder that created the session or an Owner door
    /// ([`summrise_core::may_write_goal`]) may; everyone else is refused with
    /// [`PtyError::NotGoalWriter`] and nothing changes. The text is validated by [`Goal::new`], so a
    /// refused text also leaves the recorded goal untouched.
    ///
    /// Returns the goal now on the session: `Some` after a set, `None` after a clear (and after
    /// clearing a goal that was already absent — clearing is idempotent). Setting a goal is not
    /// activity: it does not postpone the idle sweeper.
    pub fn set_goal(
        &self,
        id: &SessionId,
        text: Option<&str>,
        by: &Holder,
        at_ms: i64,
    ) -> Result<Option<Goal>, PtyError> {
        let mut sessions = lock(&self.sessions);
        let session = sessions.get_mut(id).ok_or_else(|| unknown(id))?;
        if !may_write_goal(&session.holder, by) {
            return Err(PtyError::NotGoalWriter {
                id: id.as_str().to_owned(),
            });
        }
        let goal = match text {
            Some(text) => Some(Goal::new(text, by.clone(), at_ms).map_err(PtyError::Goal)?),
            None => None,
        };
        session.goal = goal.clone();
        Ok(goal)
    }

    /// The goal a live session carries, or `None` when it has none (or the id is not live).
    #[cfg(all(test, unix))]
    pub fn goal_of(&self, id: &SessionId) -> Option<Goal> {
        lock(&self.sessions)
            .get(id)
            .and_then(|session| session.goal.clone())
    }

    /// The door that opened a live session, or `None` when the id is not live.
    pub fn holder_of(&self, id: &SessionId) -> Option<Holder> {
        lock(&self.sessions)
            .get(id)
            .map(|session| session.holder.clone())
    }

    /// Close a session, kill its child and remove its row from the state document.
    ///
    /// This compatibility wrapper keeps the original `Result<()>` shape. Callers that need to know
    /// whether the device ended a session transaction use [`Self::close_with_txn`].
    pub async fn close(&self, id: &SessionId) -> Result<(), PtyError> {
        self.close_with_txn(id).await.map(|_| ())
    }

    /// Close a session and report the working session transaction the device aborted, if any.
    ///
    /// The session/state locks are released before the transaction registry is touched. The session
    /// removal elects exactly one cleanup winner when close and sweep race; `abort_session` elects
    /// exactly one ending winner when an author ends concurrently. Audit is best effort and happens
    /// after the registry has already freed the slot.
    pub async fn close_with_txn(&self, id: &SessionId) -> Result<Option<TxnId>, PtyError> {
        let state_guard = self.state_lock.lock().await;
        let session = lock(&self.sessions).remove(id).ok_or_else(|| unknown(id))?;
        let result = self.remove_rows(&[id.as_str().to_owned()]);
        // Drop the session outside the state lock: the child's exit and the reader's wake-up do not
        // need to hold the audit lock. Both locks are gone before cleanup takes the txn lock.
        drop(state_guard);
        drop(session);
        let aborted = self.abort_closed_session(id).await;
        // The terminal session is the MCP work session that owns broker contexts. Release them at
        // close, whether or not a transaction was working, so a later session cannot be refused by
        // the broker's context cap.
        if let Some(browser) = self
            .browser_cleanup
            .get()
            .and_then(std::sync::Weak::upgrade)
        {
            browser.close_broker_session(id.as_str()).await;
        }
        if result.is_ok() {
            self.publish("session.closed", serde_json::json!({ "id": id.as_str() }));
        }
        result?;
        Ok(aborted)
    }

    /// End a closed session's working transaction and best-effort audit the synthetic owner abort.
    async fn abort_closed_session(&self, id: &SessionId) -> Option<TxnId> {
        let cleanup = self.txn_cleanup.get()?;
        let now_ms = (self.clock)().min(i64::MAX as u64) as i64;
        let receipt = cleanup.txns.abort_session(
            &SessionRef::new(id.as_str()),
            TERMINAL_CLOSE_REASON,
            now_ms,
        )?;
        let txn = receipt.txn.clone();
        record_owner_abort(&cleanup.audit, &receipt, TERMINAL_CLOSE_REASON, now_ms).await;
        Some(txn)
    }

    /// The live sessions, oldest first.
    pub fn list(&self) -> Vec<SessionInfo> {
        let sessions = lock(&self.sessions);
        let mut infos: Vec<SessionInfo> = sessions
            .values()
            .map(|session| SessionInfo {
                id: session.id.clone(),
                kind: session.kind,
                started_at_ms: session.started_at_ms,
                holder: session.holder.clone(),
                goal: session.goal.clone(),
                shell: session.shell.clone(),
                rows: session.rows,
                cols: session.cols,
                cursor: session.cursor(),
                alive: session.alive(),
                pid: session.pid(),
            })
            .collect();
        infos.sort_by_key(|info| info.id.number());
        infos
    }

    /// Close every session that has been idle for the configured timeout.
    ///
    /// This is the sweeper's body, public so a test can inject a clock and call it exactly. It takes
    /// the audit/state lock because it edits `state.sessions`, and it drops the closed sessions after
    /// releasing that lock so a child's exit does not delay an audit line.
    pub async fn sweep_idle(&self) {
        let state_guard = self.state_lock.lock().await;
        let now = (self.clock)();
        let expired: Vec<Session> = {
            let mut sessions = lock(&self.sessions);
            let ids: Vec<SessionId> = sessions
                .iter()
                .filter(|(_, session)| {
                    now.saturating_sub(session.last_active_ms) >= self.limits.idle_timeout_ms
                })
                .map(|(id, _)| id.clone())
                .collect();
            ids.iter().filter_map(|id| sessions.remove(id)).collect()
        };
        if expired.is_empty() {
            return;
        }

        let ids: Vec<SessionId> = expired.iter().map(|session| session.id.clone()).collect();
        let row_ids: Vec<String> = ids.iter().map(|id| id.as_str().to_owned()).collect();
        if let Err(error) = self.remove_rows(&row_ids) {
            eprintln!("summrise-device: the sweeper could not update the state document: {error}");
        }
        drop(state_guard);
        drop(expired);
        for id in ids {
            self.abort_closed_session(&id).await;
        }
    }

    /// Remove rows for terminal sessions this registry is not running.
    ///
    /// A process that died (or was stopped) leaves its `state.sessions` rows behind; the next start's
    /// registry knows which ids are live, so every other `pty`, `ssh` or `serial` row is a dead run's.
    /// Rows of other kinds belong to capabilities this registry does not own and are left alone.
    pub async fn reconcile_state(&self) {
        let _state = self.state_lock.lock().await;
        let live: HashSet<String> = lock(&self.sessions)
            .keys()
            .map(|id| id.as_str().to_owned())
            .collect();
        let mut state = match self.store.load() {
            Ok(state) => state,
            Err(error) => {
                eprintln!(
                    "summrise-device: cannot reconcile the terminal rows in the state document: {error}"
                );
                return;
            }
        };
        let before = state.sessions.len();
        state.sessions.retain(|row| {
            !matches!(
                row.kind,
                SessionKind::Pty | SessionKind::Ssh | SessionKind::Serial
            ) || live.contains(&row.id)
        });
        if state.sessions.len() == before {
            return;
        }
        if let Err(error) = self.store.save(&state) {
            eprintln!("summrise-device: cannot save the reconciled terminal rows: {error}");
        }
    }

    /// Add one session row to the state document.
    fn append_row(&self, row: &SessionRow) -> Result<(), PtyError> {
        let mut state = self
            .store
            .load()
            .map_err(|error| PtyError::State(error.to_string()))?;
        state.sessions.retain(|existing| existing.id != row.id);
        state.sessions.push(row.clone());
        self.store
            .save(&state)
            .map_err(|error| PtyError::State(error.to_string()))
    }

    /// Remove the named rows from the state document.
    fn remove_rows(&self, ids: &[String]) -> Result<(), PtyError> {
        let mut state = self
            .store
            .load()
            .map_err(|error| PtyError::State(error.to_string()))?;
        state.sessions.retain(|row| !ids.contains(&row.id));
        self.store
            .save(&state)
            .map_err(|error| PtyError::State(error.to_string()))
    }
}
