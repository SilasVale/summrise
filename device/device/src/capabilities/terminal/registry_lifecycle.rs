//! The terminal registry's session lifecycle: create, goals, close, list, the idle sweep
//! and the state reconciliation, plus its Drop.
//!
//! Split out of `capabilities::terminal` as a pure move; the parent declares the module so
//! the inherent methods keep their `PtyRegistry` paths.

use super::*;
use serde_json::Value;

impl PtyRegistry {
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
        self.create_in_task(holder, None, goal, target, rows, cols)
            .await
    }

    /// [`Self::create`] under a task: the session records the task id and `session.opened` carries
    /// it, so the task's sessions list and the event stream join on the same attribution.
    pub async fn create_in_task(
        &self,
        holder: Holder,
        task: Option<&summrise_core::TaskId>,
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
        let mut session = match target {
            CreateTarget::Pty { shell } => {
                self.spawn_pty(&resolve_shell(shell)?, rows, cols, &holder, goal.as_ref())?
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
        session.task_id = task.map(|task| task.as_str().to_owned());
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
        let mut opened = serde_json::json!({ "id": id.as_str(), "kind": kind.as_str() });
        if let Some(task) = task {
            opened["task_id"] = serde_json::json!(task.as_str());
        }
        self.publish("session.opened", opened);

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

    /// Transfer a live session to another holder (operator takeover → `Holder::panel()`, handback
    /// → the AI holder). Answers `false` when the id is not live; the caller rolls back its own
    /// transfers on failure. This is the session-holder half of an atomic handover: the task
    /// store's `handover_task`/`handback_task` is the other half.
    pub fn set_holder(&self, id: &SessionId, holder: &Holder) -> bool {
        let mut sessions = lock(&self.sessions);
        match sessions.get_mut(id) {
            Some(session) => {
                session.holder = holder.clone();
                true
            }
            None => false,
        }
    }

    /// The task id a live session was created under, when it was created under one.
    #[allow(dead_code)]
    pub fn task_of(&self, id: &SessionId) -> Option<String> {
        lock(&self.sessions)
            .get(id)
            .and_then(|session| session.task_id.clone())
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
        self.close_with_txn_inner(id, "terminal.close", None, None, true)
            .await
    }

    /// Close a session on behalf of the MCP `terminal.close` tool: the call path publishes the
    /// `task.session` closed event with its trace, so the registry only closes and aborts.
    pub(crate) async fn close_with_txn_quiet(
        &self,
        id: &SessionId,
    ) -> Result<Option<TxnId>, PtyError> {
        self.close_with_txn_inner(id, "terminal.close", None, None, false)
            .await
    }

    /// Close a session from a named lifecycle source, announcing `task.session` closed with the
    /// closing tool and optional call trace/subject (D14). Used by the MCP tool path only; plain
    /// `close_with_txn`/`close` keep the generic source for panel and legacy callers.
    #[allow(dead_code)]
    pub(crate) async fn close_with_txn_from(
        &self,
        id: &SessionId,
        tool: &str,
        trace: Option<&str>,
        subject: Option<&Value>,
    ) -> Result<Option<TxnId>, PtyError> {
        self.close_with_txn_inner(id, tool, trace, subject, true)
            .await
    }

    async fn close_with_txn_inner(
        &self,
        id: &SessionId,
        tool: &str,
        trace: Option<&str>,
        subject: Option<&Value>,
        announce_task: bool,
    ) -> Result<Option<TxnId>, PtyError> {
        let state_guard = self.state_lock.lock().await;
        let session = lock(&self.sessions).remove(id).ok_or_else(|| unknown(id))?;
        let task_id = session.task_id.clone();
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
            let mut closed = serde_json::json!({ "id": id.as_str() });
            if let Some(task_id) = task_id {
                closed["task_id"] = serde_json::json!(task_id);
            }
            self.publish("session.closed", closed);
            if announce_task {
                self.announce_task_session_closed(id, tool, trace, subject);
            }
        }
        result?;
        Ok(aborted)
    }

    /// Record the closed state on the task that owned the session and publish `task.session`
    /// closed. Covers every close path that does not go through the MCP tool's finish hook:
    /// panel/legacy `close`, the idle sweeper and explicit `close_with_txn` callers. The task
    /// record is updated whether or not a bus is attached.
    fn announce_task_session_closed(
        &self,
        id: &SessionId,
        tool: &str,
        trace: Option<&str>,
        subject: Option<&Value>,
    ) {
        let Some(cleanup) = self.txn_cleanup.get() else {
            return;
        };
        let Some((task_id, opened)) = cleanup
            .txns
            .close_task_session(&SessionRef::new(id.as_str()))
        else {
            return;
        };
        let mut payload = serde_json::json!({
            "task_id": task_id.as_str(),
            "state": "closed",
            "session_id": id.as_str(),
            "kind": "terminal",
            "tool": tool,
            "started_at_ms": opened.started_at_ms,
        });
        if let Some(trace) = trace {
            payload["call"] = serde_json::json!(trace);
        }
        let bus = self.bus.get().map(Arc::as_ref);
        let _ = crate::mcp::publish_task_event(bus, "task.session", subject, trace, payload);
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
                task_id: session.task_id.clone(),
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
                    // Sessions the operator holds (a handed-over task's terminals, or pages the
                    // operator opened) are not idle AI work: the sweeper must not close them
                    // while the operator owns them.
                    let operator_held = matches!(
                        session.holder.kind,
                        summrise_core::HolderKind::Panel | summrise_core::HolderKind::Console
                    );
                    !operator_held
                        && now.saturating_sub(session.last_active_ms) >= self.limits.idle_timeout_ms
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
            self.announce_task_session_closed(&id, "terminal.sweep", None, None);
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

impl Drop for PtyRegistry {
    fn drop(&mut self) {
        // Dropping the device must not leave shells running. The registry is gone, so no other thread
        // can be using these sessions; each Drop kills and reaps its child.
        let sessions = self
            .sessions
            .get_mut()
            .unwrap_or_else(|poison| poison.into_inner());
        sessions.clear();
    }
}
