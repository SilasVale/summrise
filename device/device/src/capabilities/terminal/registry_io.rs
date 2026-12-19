//! The terminal registry's per-session I/O: write, read (plain, limited and waiting), the
//! screen tail and resize.
//!
//! Split out of `capabilities::terminal` as a pure move; the parent imports the methods so
//! every `PtyRegistry` path keeps working.

use super::*;

impl PtyRegistry {
    /// Write UTF-8 bytes to a session's input.
    ///
    /// A PTY write is a blocking syscall: a shell that stops reading fills the line-discipline
    /// queue until it blocks. A serial write is blocking for the same reason: a flow-controlled
    /// line can fill the driver's buffer. So a blocking write runs on a blocking thread and this
    /// caller waits at most [`Limits::write_timeout_ms`]; the session map is never held while it
    /// blocks, and the async worker is free even when the far end is wedged. An SSH write is async
    /// and bounded by the same deadline.
    ///
    /// A timed-out PTY task keeps the session's write gate set until it returns, so a second write
    /// fails fast with [`PtyError::WriteBusy`] instead of parking another task behind the same
    /// queue. The task writes in [`WRITE_CHUNK_BYTES`] chunks and checks its deadline between them,
    /// so a large payload does not become one unbounded `write_all`.
    pub async fn write(&self, id: &SessionId, bytes: &[u8]) -> Result<usize, PtyError> {
        if bytes.len() > self.limits.max_input_bytes {
            return Err(PtyError::InputTooLarge {
                bytes: bytes.len(),
                max: self.limits.max_input_bytes,
            });
        }

        let (writer, gate) = {
            let mut sessions = lock(&self.sessions);
            let session = sessions.get_mut(id).ok_or_else(|| unknown(id))?;
            session.last_active_ms = (self.clock)();
            (session.write_handle(), Arc::clone(&session.write_gate))
        };

        if gate.swap(true, Ordering::SeqCst) {
            return Err(PtyError::WriteBusy {
                id: id.as_str().to_owned(),
            });
        }

        let timeout_ms = self.limits.write_timeout_ms;
        let payload = bytes.to_vec();
        match writer {
            WriteHandle::Blocking(writer) => {
                let task_writer = Arc::clone(&writer);
                let task_gate = Arc::clone(&gate);
                let task = tokio::task::spawn_blocking(move || {
                    // Whatever happens to this task — success, I/O error, deadline, panic — the
                    // gate is cleared only when the task is really done with the writer.
                    let _gate = WriteGate(task_gate);
                    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
                    let mut writer = lock(&task_writer);
                    write_chunks(&mut **writer, &payload, deadline)
                });

                match tokio::time::timeout(Duration::from_millis(timeout_ms), task).await {
                    Ok(Ok(Ok(()))) => Ok(bytes.len()),
                    Ok(Ok(Err(error))) if error.kind() == io::ErrorKind::TimedOut => {
                        Err(PtyError::WriteTimeout {
                            id: id.as_str().to_owned(),
                            timeout_ms,
                        })
                    }
                    Ok(Ok(Err(error))) => Err(PtyError::Io(error)),
                    Ok(Err(error)) => Err(PtyError::Backend(format!(
                        "session {}: the writer task failed: {error}",
                        id.as_str()
                    ))),
                    Err(_) => Err(PtyError::WriteTimeout {
                        id: id.as_str().to_owned(),
                        timeout_ms,
                    }),
                }
            }
            WriteHandle::Ssh(session) => {
                let task_gate = Arc::clone(&gate);
                let deadline = Instant::now() + Duration::from_millis(timeout_ms);
                let write = async move {
                    // The gate follows the write future: on success, error, or cancellation by the
                    // outer timeout, the next write is allowed to try.
                    let _gate = WriteGate(task_gate);
                    session.write(&payload, deadline).await
                };
                match tokio::time::timeout(Duration::from_millis(timeout_ms), write).await {
                    Ok(Ok(written)) => Ok(written),
                    Ok(Err(ssh::SshError::WriteTimeout)) => Err(PtyError::WriteTimeout {
                        id: id.as_str().to_owned(),
                        timeout_ms,
                    }),
                    Ok(Err(error)) => Err(PtyError::Ssh(error)),
                    Err(_) => Err(PtyError::WriteTimeout {
                        id: id.as_str().to_owned(),
                        timeout_ms,
                    }),
                }
            }
        }
    }

    /// Copy a session's output from `cursor` to the current end, with the session's end facts.
    pub fn read(&self, id: &SessionId, cursor: u64) -> Result<ReadAnswer, PtyError> {
        self.read_with_limit(id, cursor, None)
    }

    /// Copy at most `limit` bytes of a session's output from `cursor`, oldest first.
    ///
    /// **THE REGISTRY LOCK IS NOT HELD ACROSS THE RING.** A live session's reader thread — the
    /// flood's — holds that session's output lock on every chunk it appends, so this takes the
    /// output handle under the registry lock, releases the registry, and only then waits for the
    /// ring. A read therefore cannot park every other terminal call (`list`, `create`, `write`,
    /// `close`) behind a busy feed; it waits for at most the chunk in flight.
    ///
    /// `limit` pages a retained tail without changing what a cursor means: the answered cursor
    /// advances by the bytes carried, and `None` is the whole retained tail — exactly what
    /// [`read`](Self::read) has always returned.
    pub fn read_with_limit(
        &self,
        id: &SessionId,
        cursor: u64,
        limit: Option<usize>,
    ) -> Result<ReadAnswer, PtyError> {
        let output = self.output_handle(id)?;
        Ok(read_output(&output, cursor, limit)?.0)
    }

    /// Append output to a live session's ring, exactly as its reader would.
    ///
    /// Test-only: the console transport's lag test needs a producer it can pace. A real pty would
    /// make the flood a shell command whose rate is the platform's, and the test would then be
    /// measuring the shell. This writes the same ring [`read_with_limit`](Self::read_with_limit)
    /// serves from, so the follow, its cursor and its ring boundary are the real ones.
    #[cfg(test)]
    pub(crate) fn push_output_for_test(
        &self,
        id: &SessionId,
        bytes: &[u8],
    ) -> Result<(), PtyError> {
        let output = self.output_handle(id)?;
        lock(&output).push(bytes);
        Ok(())
    }

    /// The live session's output handle, its idle clock refreshed, with the registry released when
    /// this returns.
    pub(super) fn output_handle(&self, id: &SessionId) -> Result<Arc<Mutex<Output>>, PtyError> {
        let mut sessions = lock(&self.sessions);
        let session = sessions.get_mut(id).ok_or_else(|| unknown(id))?;
        session.last_active_ms = (self.clock)();
        Ok(Arc::clone(&session.output))
    }

    /// Read, waiting up to `wait` for output when the cursor is already at the end.
    ///
    /// This is the panel's long poll. A read that has nothing to return parks on the session's
    /// notifier instead of making the browser ask again every 150 ms; an append wakes it, and the
    /// deadline is the answer when nothing arrives. A wait of zero is exactly [`read`].
    pub async fn read_wait(
        &self,
        id: &SessionId,
        cursor: u64,
        wait: Duration,
    ) -> Result<ReadAnswer, PtyError> {
        self.read_wait_with_limit(id, cursor, wait, None).await
    }

    /// [`read_wait`](Self::read_wait) with an optional byte cap.
    ///
    /// A cap is a page, not a wait: as soon as the ring retains bytes after the cursor the read
    /// answers with at most `limit` of them, and the wait only happens at the end where there is
    /// nothing to page. The registry lock is released before the ring lock in every iteration, so
    /// a long poll on a flooded session cannot hold another terminal call.
    pub async fn read_wait_with_limit(
        &self,
        id: &SessionId,
        cursor: u64,
        wait: Duration,
        limit: Option<usize>,
    ) -> Result<ReadAnswer, PtyError> {
        if wait.is_zero() {
            return match limit {
                None => self.read(id, cursor),
                Some(limit) => self.read_with_limit(id, cursor, Some(limit)),
            };
        }
        let deadline = Instant::now() + wait;
        loop {
            let (answer, notify) = {
                let output = self.output_handle(id)?;
                read_output(&output, cursor, limit)?
            };
            if !answer.data.is_empty() || !answer.alive || wait.is_zero() {
                return Ok(answer);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(answer);
            }
            tokio::select! {
                _ = notify.notified() => {}
                _ = tokio::time::sleep(remaining) => return Ok(answer),
            }
        }
    }

    /// The tail of a session's output as a person would see it, without moving the read cursor.
    ///
    /// `read` is for a client that replays bytes; this is for a client that wants to know what is
    /// on the screen *now*. Escape sequences are removed (`read` leaves them for the terminal that
    /// will render them), `\r` is dropped, and only the last `lines` lines are returned. It counts
    /// as activity for the idle sweeper, because a client watching a screen is using the session.
    pub fn screen(&self, id: &SessionId, lines: usize) -> Result<String, PtyError> {
        let output = self.output_handle(id)?;
        let bytes = lock(&output).ring.snapshot();
        Ok(screen_text(&bytes, lines))
    }

    /// The live session's output handle for a read-only observer: unlike [`Self::output_handle`]
    /// it never refreshes the idle clock, so observing a screen is not activity.
    fn observe_output_handle(&self, id: &SessionId) -> Result<Arc<Mutex<Output>>, PtyError> {
        let sessions = lock(&self.sessions);
        let session = sessions.get(id).ok_or_else(|| unknown(id))?;
        Ok(Arc::clone(&session.output))
    }

    /// Read-only screen text for an observer: the newest `lines` lines of the ring, cut to the
    /// newest `max_bytes` bytes on a character boundary. Never refreshes the idle clock and never
    /// counts as activity. Answers `(text, total_bytes_seen, truncated)`.
    pub(crate) fn observe_screen(
        &self,
        id: &SessionId,
        lines: usize,
        max_bytes: usize,
    ) -> Result<(String, u64, bool), PtyError> {
        let output = self.observe_output_handle(id)?;
        let (bytes, total) = {
            let output = lock(&output);
            (output.ring.snapshot(), output.ring.total())
        };
        let text = screen_text(&bytes, lines);
        let (text, truncated) = tail_on_char_boundary(&text, max_bytes);
        Ok((text, total, truncated))
    }

    /// Park a read-only observer until new output arrives on `id` or `wait` elapses. `seen` is the
    /// ring's total bytes when the observer last looked; answers the current total (equal to
    /// `seen` on a quiet timeout). Never refreshes the idle clock and never counts as activity.
    pub(crate) async fn observe_wait(
        &self,
        id: &SessionId,
        seen: u64,
        wait: std::time::Duration,
    ) -> Result<u64, PtyError> {
        let deadline = Instant::now() + wait;
        loop {
            let (total, notify) = {
                let output = self.observe_output_handle(id)?;
                let output = lock(&output);
                (output.ring.total(), Arc::clone(&output.notify))
            };
            if total != seen {
                return Ok(total);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(total);
            }
            tokio::select! {
                _ = notify.notified() => {}
                _ = tokio::time::sleep(remaining) => return Ok(total),
            }
        }
    }

    /// Whether `id` is still live in the registry.
    pub(crate) fn observe_alive(&self, id: &SessionId) -> bool {
        lock(&self.sessions).contains_key(id)
    }

    /// Resize the terminal; a local shell receives `SIGWINCH` and reflows, an SSH shell gets a
    /// window-change request. A serial line has no window, so its resize is a successful no-op.
    ///
    /// The PTY's resize is synchronous and runs under the session map; SSH's awaits the channel, so
    /// it runs after the map is released and the dimensions are updated afterwards.
    pub async fn resize(&self, id: &SessionId, rows: u16, cols: u16) -> Result<(), PtyError> {
        validate_size(rows, cols)?;
        let ssh = {
            let mut sessions = lock(&self.sessions);
            let session = sessions.get_mut(id).ok_or_else(|| unknown(id))?;
            session.last_active_ms = (self.clock)();
            match &session.backend {
                Backend::Pty(backend) => {
                    backend
                        .master
                        .resize(PtySize {
                            rows,
                            cols,
                            pixel_width: 0,
                            pixel_height: 0,
                        })
                        .map_err(|error| {
                            PtyError::Backend(format!("cannot resize the pseudo-terminal: {error}"))
                        })?;
                    None
                }
                Backend::Ssh(backend) => Some(Arc::clone(&backend.session)),
                Backend::Serial(_) => {
                    // A line has no window to reflow. This is a successful no-op rather than an
                    // error: a client that resizes every session uniformly must not have to know
                    // which kinds have a window, and the old backend no-opped it too.
                    None
                }
            }
        };
        if let Some(session) = ssh {
            session.resize(rows, cols).await.map_err(PtyError::Ssh)?;
        }
        if let Some(session) = lock(&self.sessions).get_mut(id) {
            session.rows = rows;
            session.cols = cols;
        }
        Ok(())
    }
}

/// Cut `text` to at most `max_bytes` bytes, keeping the newest tail on a character boundary.
fn tail_on_char_boundary(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    let mut start = text.len().saturating_sub(max_bytes);
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    (text[start..].to_owned(), true)
}
