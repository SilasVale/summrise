//! One rule's executor: bind with the bounded ladder, accept, carry both
//! directions, and record what happened on the way out.
//!
//! Extracted from `forward.rs` (the second `ForwardRegistry` impl, now empty
//! there); the methods stay inherent on the registry, so call sites keep the
//! same names.

use super::*;

impl ForwardRegistry {
    /// One rule's executor: bind, then accept and carry, until the token is cancelled.
    ///
    /// **THE LADDER IS BOUNDED, AND THAT IS THE POINT.** A permanent conflict (something else owns
    /// the port, the address does not exist on this machine) must leave the row VISIBLE with its
    /// error after four attempts rather than retry forever behind a table that looks merely quiet.
    pub(super) async fn run_executor(
        self: Arc<Self>,
        rule: Rule,
        cancel: Cancel,
        ladder: Vec<u64>,
    ) {
        let address = rule.listen.clone();
        let mut listener: Option<tokio::net::TcpListener> = None;
        // A supervised rule re-runs this ladder with its own bounded `backoff_ms`; a legacy rule
        // keeps the original four steps byte for byte.
        for (attempt, delay_ms) in ladder.iter().enumerate() {
            if *delay_ms > 0 {
                let slept = tokio::select! {
                    () = cancel.cancelled() => false,
                    () = tokio::time::sleep(Duration::from_millis(*delay_ms)) => true,
                };
                if !slept {
                    return;
                }
            }
            self.update(&rule.name, |st| st.attempts = attempt as u64 + 1);
            match tokio::net::TcpListener::bind(&address).await {
                Ok(bound) => {
                    listener = Some(bound);
                    self.update(&rule.name, |st| {
                        st.listening = true;
                        st.since_ms = Some(now_ms());
                        st.last_error = None;
                    });
                    let max_bytes = rule
                        .supervise
                        .as_ref()
                        .map(|config| config.log.max_bytes)
                        .unwrap_or(EVENTS_MAX_BYTES);
                    record_event_async(
                        self.events.clone(),
                        json!({
                            "ts_ms": now_ms(),
                            "event": "forward.listening",
                            "rule": rule.name,
                            "listen": rule.listen,
                        }),
                        max_bytes,
                    );
                    // A supervised generation's first successful bind is `started` (health
                    // `starting`, restarts 0). A legacy rule writes no lifecycle row at all.
                    if Self::audited(&rule) {
                        let restarts = self.supervision(&rule.name).restarts;
                        self.emit(
                            &rule,
                            EventKind::Started,
                            EventHealth::Starting,
                            restarts,
                            ReasonKind::None,
                            false,
                        );
                    }
                    break;
                }
                Err(error) => {
                    // The sentence names the ADDRESS and the REASON: "bind failed" alone is the
                    // sentence an operator cannot act on.
                    let reason = format!(
                        "binding {address} for rule \"{}\" failed: {error}",
                        rule.name
                    );
                    self.update(&rule.name, |st| st.last_error = Some(reason));
                    // **A FAILURE THE ADDRESS CAUSES DOES NOT GET THE LADDER.** `EADDRNOTAVAIL` is
                    // "no interface has this address" and `EACCES`/`EPERM` is "this process may not
                    // bind that port"; neither changes by waiting, so the four attempts are 21
                    // seconds spent behind a row that reports only at the end. `EADDRINUSE` is the
                    // case the ladder was written for and keeps it.
                    if is_permanent_bind(&error) {
                        // A bind the address itself refuses cannot change on a retry: this is the
                        // `bind` failure class, observed not inferred from a rule field.
                        if Self::audited(&rule) {
                            let restarts = self.supervision(&rule.name).restarts;
                            self.emit(
                                &rule,
                                EventKind::Failed,
                                EventHealth::Failed,
                                restarts,
                                ReasonKind::Bind,
                                cancel.is_cancelled(),
                            );
                        }
                        return;
                    }
                    if attempt + 1 == ladder.len() {
                        // The ladder is spent. The row stays, with its error.
                        return;
                    }
                }
            }
        }
        let Some(listener) = listener else {
            return;
        };

        loop {
            let accepted = tokio::select! {
                () = cancel.cancelled() => return,
                accepted = listener.accept() => accepted,
            };
            match accepted {
                Ok((stream, peer)) => {
                    // THE COUNT MOVES WHEN A CONNECTION IS CARRIED, NOT WHEN ONE IS ACCEPTED (see
                    // `carry`: it increments after the pipes finish). An accepted-then-refused
                    // connection is exactly the case D6 writes a LOG line for, and counting it as
                    // carried would make `connections` mean "how many arrived" while its name and
                    // the panel read "how many worked".
                    let registry = Arc::clone(&self);
                    let rule = rule.clone();
                    tokio::spawn(async move {
                        registry.carry(&rule, stream, peer).await;
                    });
                }
                Err(error) => {
                    // ONE FAILED `accept` DOES NOT END THE LISTENER. A transient error here (a
                    // connection reset during the handshake, a file-descriptor peak) would otherwise
                    // silently take the rule down while its row still said `listening: true`.
                    self.update(&rule.name, |st| {
                        st.last_error =
                            Some(format!("accept failed for rule \"{}\": {error}", rule.name));
                    });
                }
            }
        }
    }

    pub(super) fn update(&self, name: &str, f: impl FnOnce(&mut ForwardState)) {
        let mut inner = lock(&self.inner);
        if let Some(state) = inner.states.get_mut(name) {
            f(state);
        }
    }

    /// Carry ONE accepted connection: open `via`, open the channel to `target`, pump both ways.
    ///
    /// **A HALF-CLOSE IS A HALF-CLOSE, NOT A HANG-UP.** Each direction ends on its own terms: when a
    /// copy reaches EOF it SHUTS DOWN the destination's write half and the other copy keeps
    /// running until its own EOF. The obvious version — return as soon as either direction ends —
    /// LOSES the answer for the commonest client there is, one that sends its request and then
    /// shuts down its write half: the response arrives 30 ms later and the forwarder has already
    /// closed. A forwarder that truncates responses is worse than none, because the client sees a
    /// short body rather than a refusal.
    async fn carry(&self, rule: &Rule, client: tokio::net::TcpStream, peer: std::net::SocketAddr) {
        let target = match hostport(&rule.target) {
            Some(parts) => parts,
            None => {
                self.audit_refusal(
                    rule,
                    peer,
                    "the rule's target could not be read as host:port",
                );
                return;
            }
        };
        let via = match ViaSpec::parse(&rule.via) {
            Ok(parsed) => parsed,
            Err(message) => {
                self.audit_refusal(rule, peer, &message);
                return;
            }
        };
        let auth = self.credential(rule);
        let opened = tokio::time::timeout(
            Duration::from_millis(OPEN_TIMEOUT_MS),
            ssh::open(
                &via.host,
                via.port,
                &via.user,
                &auth,
                rule.host_key.as_deref(),
                &self.known_hosts,
            ),
        )
        .await;
        let handle = match opened {
            Ok(Ok(handle)) => handle,
            Ok(Err(error)) => {
                let message = format!("connecting to via {via} failed: {error}");
                self.update(&rule.name, |st| st.last_error = Some(message.clone()));
                self.audit_refusal(rule, peer, &message);
                return;
            }
            Err(_) => {
                let message =
                    format!("connecting to via {via} did not finish within {OPEN_TIMEOUT_MS} ms");
                self.update(&rule.name, |st| st.last_error = Some(message.clone()));
                self.audit_refusal(rule, peer, &message);
                return;
            }
        };
        let stream =
            match ssh::open_forward(&handle, (&target.0, target.1), (peer.ip(), peer.port())).await
            {
                Ok(stream) => stream,
                Err(error) => {
                    let message = error.to_string();
                    self.update(&rule.name, |st| st.last_error = Some(message.clone()));
                    self.audit_refusal(rule, peer, &message);
                    return;
                }
            };
        if let Err(error) = pipe_bidirectional(client, stream).await {
            self.update(&rule.name, |st| st.last_error = Some(error.to_string()));
        } else {
            // THE CARRIED CONNECTION IS COUNTED HERE, once both directions ended without an error.
            self.update(&rule.name, |st| st.connections += 1);
            // A SUCCESS CLEARS THE PREVIOUS FAILURE. Otherwise a rule that answered one bad
            // connection reads as broken forever, which is the state an operator then acts on.
            self.update(&rule.name, |st| st.last_error = None);
        }
    }

    /// The credential a rule uses for `via`.
    ///
    /// **THE RULE CARRIES ITS OWN, AND THAT IS WHY `Auth` GREW `Serialize`.** `terminal.create` takes
    /// the credential from the caller and holds it in memory for the session; a rule OUTLIVES that
    /// caller, and its executor must be able to reach `via` at boot with nobody present. So the
    /// credential is part of the row, stored beside it — one file, one commit point, one thing to
    /// delete when a rule is removed.
    ///
    /// **IT IS NOT A SERVER SECRET STORE**, and the difference is stated rather than implied: the
    /// file is `<data>/forwards.json`, protected by whatever protects `<data>` (the install's own
    /// ACL, which already holds this device's registration token). A host that needs a credential
    /// store of its own is a different design, and this one does not pretend to be it.
    fn credential(&self, rule: &Rule) -> Auth {
        rule.auth.clone()
    }

    /// Record a connection that did not work: who arrived, which rule, and why.
    ///
    /// **A SUCCESSFUL CONNECTION IS COUNTED, NOT WRITTEN TO DISK.** Written literally, "one line per
    /// connection" is a file written on the busiest path this module has, where a rule carrying a
    /// UI's requests appends hundreds of lines a minute. The count lives in the row, and the LOG
    /// keeps the failures, which are the ones an operator asks "who tried, and why did it fail"
    /// about.
    fn audit_refusal(&self, rule: &Rule, peer: std::net::SocketAddr, reason: &str) {
        record_event_async(
            self.events.clone(),
            json!({
                "ts_ms": now_ms(),
                "event": "forward.refused",
                "rule": rule.name,
                "listen": rule.listen,
                "target": rule.target,
                "via": rule.via,
                "from": peer.to_string(),
                "reason": reason,
            }),
            EVENTS_MAX_BYTES,
        );
    }
}
