//! The terminal registry's session spawners: the PTY, SSH and serial create paths.
//!
//! Split out of `capabilities::terminal` as a pure move; the parent declares the module so
//! the inherent methods keep their `PtyRegistry` paths.

use super::*;

impl PtyRegistry {
    /// Open the PTY, spawn the shell, and start the reader thread.
    pub(super) fn spawn_pty(
        &self,
        shell: &str,
        rows: u16,
        cols: u16,
        holder: &Holder,
        goal: Option<&Goal>,
    ) -> Result<Session, PtyError> {
        let number = self.next_number.fetch_add(1, Ordering::SeqCst);
        let id = SessionId::mint(number);
        let started_at_ms = (self.clock)();

        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| {
                PtyError::Backend(format!("cannot open a pseudo-terminal: {error}"))
            })?;

        // The shell inherits the device's environment and working directory; no capability-level
        // sandbox applies to a terminal.
        let command = CommandBuilder::new(shell);
        let mut child = pair
            .slave
            .spawn_command(command)
            .map_err(|error| PtyError::Backend(format!("cannot start {shell}: {error}")))?;

        // The child holds its own slave descriptor. Keeping this one would keep the master's reader
        // from ever seeing EOF after the shell exits (the old agent's round-87 trap): drop it here.
        drop(pair.slave);

        // A SPAWNED CHILD MUST NOT OUTLIVE A FAILED SETUP. `spawn_command` succeeded, so the shell is
        // already running in its own session; if the reader or the writer cannot be taken, returning
        // an error would leave a shell with no session and no reader, and nothing to reap it.
        let reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(PtyError::Backend(format!(
                    "cannot read the pseudo-terminal: {error}"
                )));
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(PtyError::Backend(format!(
                    "cannot write the pseudo-terminal: {error}"
                )));
            }
        };
        // The console's line-ending rule is applied HERE, on the PTY backend's own writer, and to
        // nothing else: a serial line carries binary traffic and an SSH session is a byte stream,
        // so a translation on the shared write handle would corrupt both.
        let writer: Box<dyn Write + Send> = Box::new(PtyInput::new(writer));

        let output = Arc::new(Mutex::new(Output {
            ring: Ring::new(self.limits.buffer_bytes),
            notify: Arc::new(tokio::sync::Notify::new()),
            eof: false,
            closed: false,
            end: EndFacts::default(),
        }));
        // portable-pty's Unix spawn calls setsid(), so this pid is the child's session and process
        // group id; the descendants a close has to reach inherit it.
        let pid = child.process_id();
        let child = Arc::new(Mutex::new(child));
        let thread_output = Arc::clone(&output);
        let thread_child = Arc::clone(&child);
        let thread_name = format!("summrise-pty-reader-{id}");
        let thread = thread::Builder::new().name(thread_name);
        if let Err(error) = thread.spawn(move || {
            drain_reader(reader, thread_output, thread_child, pid);
        }) {
            let mut child = lock(&child);
            let _ = child.kill();
            let _ = child.wait();
            return Err(PtyError::Backend(format!(
                "cannot start the session's reader thread: {error}"
            )));
        }

        Ok(Session {
            id,
            kind: Kind::Pty,
            holder: holder.clone(),
            task_id: None,
            goal: goal.cloned(),
            shell: shell.to_owned(),
            started_at_ms,
            backend: Backend::Pty(PtyBackend {
                master: pair.master,
                writer: Arc::new(Mutex::new(writer)),
                child,
                pid,
            }),
            write_gate: Arc::new(AtomicBool::new(false)),
            output,
            rows,
            cols,
            last_active_ms: started_at_ms,
        })
    }

    /// Connect one SSH session and start the task that drains it into the shared ring.
    ///
    /// The task is the SSH counterpart of [`spawn_pty`]'s reader thread: the same [`Ring`], the same
    /// caps, and the same `eof`/`closed` facts. It holds only the output half and the ring; the
    /// session's connection handle stays in [`SshBackend`], and dropping the session aborts the
    /// task after marking the output closed.
    pub(super) async fn spawn_ssh(
        &self,
        target: &SshTarget<'_>,
        rows: u16,
        cols: u16,
        holder: &Holder,
        goal: Option<&Goal>,
    ) -> Result<Session, PtyError> {
        let number = self.next_number.fetch_add(1, Ordering::SeqCst);
        let id = SessionId::mint(number);
        let started_at_ms = (self.clock)();

        let mut session = ssh::connect(
            target.host,
            target.port,
            target.user,
            target.auth,
            rows,
            cols,
            target.host_key,
            &self.known_hosts,
        )
        .await
        .map_err(PtyError::Ssh)?;
        let Some(mut reader) = session.take_reader() else {
            return Err(PtyError::Backend(
                "the SSH session has no output half".to_owned(),
            ));
        };
        let label = session.label();
        let session = Arc::new(session);

        let output = Arc::new(Mutex::new(Output {
            ring: Ring::new(self.limits.buffer_bytes),
            notify: Arc::new(tokio::sync::Notify::new()),
            eof: false,
            closed: false,
            end: EndFacts::default(),
        }));
        let task_output = Arc::clone(&output);
        let reader_task = tokio::spawn(async move {
            while let Some(chunk) = reader.next_chunk().await {
                let mut output = lock(&task_output);
                if output.closed {
                    return;
                }
                output.push(&chunk);
            }
            lock(&task_output).finish();
        });

        Ok(Session {
            id,
            kind: Kind::Ssh,
            holder: holder.clone(),
            task_id: None,
            goal: goal.cloned(),
            shell: label,
            started_at_ms,
            backend: Backend::Ssh(SshBackend {
                session,
                reader: Some(reader_task),
            }),
            write_gate: Arc::new(AtomicBool::new(false)),
            output,
            rows,
            cols,
            last_active_ms: started_at_ms,
        })
    }

    /// Open one serial port and start the thread that drains it into the shared ring.
    ///
    /// The open is blocking (a flaky adapter can take seconds to answer), so it runs on the
    /// blocking pool and the caller waits without occupying a worker. The reader gets a cloned
    /// handle: its blocking read then never holds the writer's mutex, and a write cannot wait for a
    /// read's poll interval.
    ///
    /// Framing is validated before the port is touched, and a value the port itself rejects comes
    /// back as [`PtyError::Serial`] (or [`PtyError::SerialAccess`] when the OS's access check was
    /// what refused it) with the backend's message: this build never retries a rejected mode with
    /// a default one, because that would corrupt every frame on a line configured wrong.
    pub(super) async fn spawn_serial(
        &self,
        target: &SerialTarget<'_>,
        rows: u16,
        cols: u16,
        holder: &Holder,
        goal: Option<&Goal>,
    ) -> Result<Session, PtyError> {
        let number = self.next_number.fetch_add(1, Ordering::SeqCst);
        let id = SessionId::mint(number);
        let started_at_ms = (self.clock)();
        let (data_bits, parity, stop_bits) = serial_framing(target)?;

        // Claim the path before opening it: two creates racing for the same line must not both
        // apply termios settings and then interleave bytes. The map is the only exclusivity; the
        // guard below frees it on every path out of this function, including a failed open.
        let key = serial_port_key(target.port);
        {
            let mut ports = lock(&self.serial_ports);
            if let Some(holder) = ports.get(&key) {
                return Err(PtyError::PortBusy {
                    port: target.port.to_owned(),
                    holder: holder.as_str().to_owned(),
                });
            }
            ports.insert(key.clone(), id.clone());
        }
        let claim = SerialClaim {
            ports: Arc::clone(&self.serial_ports),
            key,
        };

        let port = target.port.to_owned();
        let baud = target.baud;
        let opened = tokio::task::spawn_blocking(move || {
            open_serial(&port, baud, data_bits, parity, stop_bits)
        })
        .await
        .map_err(|error| PtyError::Backend(format!("the serial open task failed: {error}")))?;
        let port = opened?;
        let reader = port.try_clone().map_err(|error| PtyError::Serial {
            port: target.port.to_owned(),
            message: format!("cannot clone the opened handle for the reader: {error}"),
        })?;
        // The trait object is a `Write` (and `Send`) through its supertraits; the shared write path
        // only needs that half, and the reader owns the cloned one.
        let writer: Box<dyn Write + Send> = port;

        let output = Arc::new(Mutex::new(Output {
            ring: Ring::new(self.limits.buffer_bytes),
            notify: Arc::new(tokio::sync::Notify::new()),
            eof: false,
            closed: false,
            end: EndFacts::default(),
        }));
        let thread_output = Arc::clone(&output);
        let thread_name = format!("summrise-serial-reader-{id}");
        let thread = thread::Builder::new().name(thread_name);
        let reader = thread
            .spawn(move || {
                drain_serial(reader, thread_output);
            })
            .map_err(|error| {
                PtyError::Backend(format!("cannot start the session's reader thread: {error}"))
            })?;

        Ok(Session {
            id,
            kind: Kind::Serial,
            holder: holder.clone(),
            task_id: None,
            goal: goal.cloned(),
            shell: target.port.to_owned(),
            started_at_ms,
            backend: Backend::Serial(SerialBackend {
                writer: Arc::new(Mutex::new(writer)),
                _claim: claim,
                reader: Some(reader),
            }),
            write_gate: Arc::new(AtomicBool::new(false)),
            output,
            rows,
            cols,
            last_active_ms: started_at_ms,
        })
    }

    /// Add one session row to the state document.
    pub(super) fn append_row(&self, row: &SessionRow) -> Result<(), PtyError> {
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
}
