//! The broker supervisor's transport: spawning the child, its instance slot and the HTTP request loop.
//!
//! Split out of `capabilities::browser::broker::supervisor` as a pure move.

use super::client::*;
use super::supervisor::*;
use super::*;

impl BrokerSupervisor {
    pub(in crate::capabilities::browser) async fn spawn(
        &self,
    ) -> Result<BrokerInstance, BrokerError> {
        match &self.launch {
            #[cfg(test)]
            BrokerLaunch::External { candidates } => {
                let mut queue = candidates.lock().expect("the mock broker queue");
                let (base, token) = queue.pop_front().ok_or_else(|| {
                    BrokerError::fatal("browser_broker_start_failed: mock broker exhausted")
                })?;
                Ok(BrokerInstance {
                    base,
                    token,
                    child: None,
                    pid: None,
                })
            }
            BrokerLaunch::Spawn { data, install } => {
                let executable = std::env::current_exe().map_err(|error| {
                    BrokerError::fatal(format!("browser_broker_start_failed: {error}"))
                })?;
                let mut child = TokioCommand::new(executable)
                    .args(broker_args(data, install))
                    .env(BROWSE_TOKEN_ENV, &self.token)
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .map_err(|error| {
                        BrokerError::fatal(format!("browser_broker_start_failed: {error}"))
                    })?;
                let pid = child.id();
                let stdout = child.stdout.take().ok_or_else(|| {
                    BrokerError::fatal("browser_broker_start_failed: no stdout pipe")
                })?;
                let mut reader = BufReader::new(stdout);
                let outcome =
                    tokio::time::timeout(BROKER_READY_TIMEOUT, read_ready_line(&mut reader)).await;
                let port = match outcome {
                    Ok(Ok(port)) => port,
                    Ok(Err(error)) => {
                        let _ = child.start_kill();
                        return Err(error);
                    }
                    Err(_) => {
                        let _ = child.start_kill();
                        return Err(BrokerError::fatal(
                            "browser_broker_start_failed: ready line timed out",
                        ));
                    }
                };
                self.set_status(|status| {
                    status.state = "ready".into();
                    status.pid = pid;
                    status.last_error = None;
                });
                Ok(BrokerInstance {
                    base: format!("http://127.0.0.1:{port}"),
                    token: self.token.clone(),
                    child: Some(child),
                    pid,
                })
            }
        }
    }

    /// The single live instance, starting it on demand. In `shadow` this is the prewarm; in `on`
    /// it is also the first tool call's connection.
    pub(in crate::capabilities::browser) async fn instance(
        &self,
    ) -> Result<tokio::sync::MutexGuard<'_, Option<BrokerInstance>>, BrokerError> {
        let mut guard = self.instance.lock().await;
        if guard.is_none() {
            self.set_status(|status| {
                status.state = "starting".into();
                status.last_error = None;
            });
            match self.spawn().await {
                Ok(instance) => *guard = Some(instance),
                Err(error) => {
                    self.set_status(|status| {
                        status.state = "unavailable".into();
                        status.last_error = Some(error.to_string());
                    });
                    return Err(error);
                }
            }
        }
        Ok(guard)
    }

    /// POST/GET one §2 endpoint. A transport failure may replace the broker once; an HTTP answer is
    /// always returned to the caller as an error rather than triggering another process.
    pub(in crate::capabilities::browser) async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
        allow_restart: bool,
    ) -> Result<Value, BrokerError> {
        let mut attempt = 0u32;
        loop {
            let mut guard = self.instance().await?;
            let instance = guard.as_ref().expect("instance() installed a broker");
            let url = format!("{}{}", instance.base, path);
            let mut request = self
                .client
                .request(method.clone(), url)
                .header(BROKER_HEADER, &instance.token);
            // `/session/open` is the one route without a capability; every other session route is
            // gated by the capability the broker minted for that exact session. Look it up by path
            // so all callers (navigate, eval, screenshot, close, the end-path close) are covered.
            if let Some(sid) = path
                .strip_prefix("/session/")
                .and_then(|rest| rest.split('/').next())
                .filter(|sid| *sid != "open")
            {
                if let Some(capability) = self
                    .capabilities
                    .lock()
                    .expect("the broker capability map")
                    .get(sid)
                    .cloned()
                {
                    request = request.header(BROKER_CAPABILITY_HEADER, capability);
                }
            }
            if let Some(body) = &body {
                // reqwest is built without its `json` feature in this crate; the wire is still
                // JSON, encoded here and parsed from `text()` below.
                let encoded = serde_json::to_string(body).map_err(|error| {
                    BrokerError::fatal(format!("broker request is not JSON: {error}"))
                })?;
                request = request
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(encoded);
            }
            let response = request.send().await.map_err(BrokerError::transport);
            match response {
                Ok(response) => {
                    let code = response.status();
                    let text = response.text().await.map_err(BrokerError::transport)?;
                    if !code.is_success() {
                        let parsed = serde_json::from_str::<Value>(&text).ok();
                        let detail = parsed
                            .as_ref()
                            .and_then(|value| value.get("error"))
                            .and_then(|value| {
                                value.get("code").and_then(Value::as_str).map(|code| {
                                    let message = value
                                        .get("message")
                                        .and_then(Value::as_str)
                                        .unwrap_or("broker request failed");
                                    format!("{code}: {message}")
                                })
                            })
                            .unwrap_or_else(|| format!("http_{}", code.as_u16()));
                        return Err(BrokerError::fatal(detail));
                    }
                    if text.trim().is_empty() {
                        return Ok(Value::Null);
                    }
                    return serde_json::from_str(&text).map_err(|error| {
                        BrokerError::fatal(format!("broker returned invalid JSON: {error}"))
                    });
                }
                Err(error) => {
                    if !error.retryable
                        || !allow_restart
                        || attempt > 0
                        || self.restarts.load(Ordering::SeqCst) > 0
                    {
                        self.set_status(|status| {
                            status.state = "unavailable".into();
                            status.last_error = Some(error.to_string());
                        });
                        return Err(error);
                    }
                    // Count only restarts actually performed, so this field means "one restart
                    // used" rather than "one failure seen".
                    self.restarts.fetch_add(1, Ordering::SeqCst);
                    attempt += 1;
                    self.set_status(|status| {
                        status.state = "restarting".into();
                        status.last_error = Some(error.to_string());
                    });
                    if let Some(instance) = guard.as_mut() {
                        if let Some(child) = instance.child.as_mut() {
                            let _ = child.start_kill();
                        }
                    }
                    *guard = None;
                }
            }
        }
    }
}
