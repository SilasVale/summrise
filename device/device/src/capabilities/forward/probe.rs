//! Probe work: the carried half (the local listener), the dedicated half (the
//! configured health target through its own SSH channel), and the single-budget
//! composition the supervisor polls.
//!
//! Extracted from `forward.rs`; the parent imports `probe_both`, so the supervisor
//! calls the same function under the same one-timeout, one-cancellation contract.

use super::*;

/// The carried half's RAW work: connect to `listen` (the listener the executor owns, not the far
/// host — a bound listener with a dead SSH hop is the half-dead case this feature exists for) and
/// judge http status/body or a carried tcp stream. NO timeout and NO cancellation `select!` here:
/// [`probe_both`] composes both halves under ONE budget and ONE `select!`. The returned verdict
/// carries the reason of the probe that actually ran, so no caller guesses a class from a field.
async fn carried_work(config: &SuperviseConfig, listen: &str) -> ProbeVerdict {
    let is_http = config.health.kind.as_deref() == Some("http");
    #[cfg(test)]
    if let Some(verdict) = gated_probe(listen) {
        return ProbeVerdict::carried(verdict.await.unwrap_or(false), is_http);
    }
    let ok = async {
        let mut stream = tokio::net::TcpStream::connect(listen).await.ok()?;
        match config.health.kind.as_deref() {
            Some("http") => {
                let path = config.health.path.as_deref().unwrap_or("/");
                let request =
                    format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
                stream.write_all(request.as_bytes()).await.ok()?;
                let mut body = Vec::new();
                while body.len() < PROBE_BODY_CAP {
                    let mut chunk = [0u8; 2048];
                    let read = stream.read(&mut chunk).await.ok()?;
                    if read == 0 {
                        break;
                    }
                    body.extend_from_slice(&chunk[..read]);
                }
                let text = String::from_utf8_lossy(&body);
                let status = text
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .and_then(|code| code.parse::<u16>().ok())
                    .unwrap_or(500);
                let expect_ok = config
                    .health
                    .expect
                    .as_deref()
                    .map(|needle| text.contains(needle))
                    .unwrap_or(true);
                Some(status < 500 && expect_ok)
            }
            _ => {
                // A carried connection can stay open with a silent service; a dead SSH hop closes
                // it from the other end, which is the signal this probe is here to observe.
                let _ = stream.write_all(b"\n").await;
                let mut byte = [0u8; 1];
                match tokio::time::timeout(Duration::from_millis(250), stream.read(&mut byte)).await
                {
                    Ok(Ok(0)) | Ok(Err(_)) => Some(false),
                    Ok(Ok(_)) | Err(_) => Some(true),
                }
            }
        }
    }
    .await
    .unwrap_or(false);
    ProbeVerdict::carried(ok, is_http)
}

/// Test-only single-half wrapper for the direct timeout/cancel test. Production composes BOTH
/// halves through [`probe_both`] under one shared budget; this wrapper is never used by a rule.
#[cfg(test)]
pub(super) async fn probe_through_tunnel(
    config: &SuperviseConfig,
    listen: &str,
    cancel: &Cancel,
) -> bool {
    if cancel.is_cancelled() {
        return false;
    }
    tokio::select! {
        () = cancel.cancelled() => false,
        verdict = tokio::time::timeout(config.timeout(), carried_work(config, listen)) => {
            matches!(verdict, Ok(verdict) if verdict.ok)
        }
    }
}

/// The observed class of an SSH failure, mapped once so no caller guesses a reason from a string.
fn ssh_reason(error: &SshError) -> ReasonKind {
    match error {
        SshError::HostKeyMismatch { .. } | SshError::HostKeyStore { .. } => ReasonKind::HostKey,
        SshError::Authentication { .. } | SshError::Key { .. } => ReasonKind::Auth,
        SshError::WriteTimeout => ReasonKind::Timeout,
        _ => ReasonKind::Transport,
    }
}

/// Test-only one-shot verdict for the dedicated `health.target` dial. A divergent target needs a
/// separate `direct-tcpip` channel, and CI has no sshd; the gate lets a test observe the mapping
/// without a far host while the real sshd remains the authority.
#[cfg(test)]
pub(super) static TARGET_PROBE_GATE: std::sync::OnceLock<
    std::sync::Mutex<
        HashMap<
            String,
            tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<ProbeVerdict>>,
        >,
    >,
> = std::sync::OnceLock::new();

#[cfg(test)]
async fn gated_target_probe(listen: &str) -> Option<ProbeVerdict> {
    let slot = TARGET_PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    let sender = slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get(listen)?
        .clone();
    let (verdict, receiver) = tokio::sync::oneshot::channel();
    sender.send(verdict).ok()?;
    receiver.await.ok()
}

/// The dedicated `health.target` half's RAW work: prove a divergent target through its OWN bounded
/// `direct-tcpip` channel so it is OBSERVED, not silently assumed equal to `rule.target`. NO timeout
/// and NO cancellation `select!` here: [`probe_both`] supplies both. The handle and stream drop on
/// every path, including when the shared deadline cancels this work.
async fn target_work(
    config: &SuperviseConfig,
    rule: &Rule,
    known_hosts: &KnownHosts,
    target: &str,
) -> ProbeVerdict {
    #[cfg(test)]
    if let Some(verdict) = gated_target_probe(&rule.listen).await {
        return verdict;
    }
    let Some(target) = hostport(target) else {
        return ProbeVerdict::failure(ReasonKind::Unspecified);
    };
    let is_http = config.health.kind.as_deref() == Some("http");
    let work = async {
        let via = ViaSpec::parse(&rule.via).map_err(|_| ReasonKind::Transport)?;
        let handle = ssh::open(
            &via.host,
            via.port,
            &via.user,
            &rule.auth,
            rule.host_key.as_deref(),
            known_hosts,
        )
        .await
        .map_err(|error| ssh_reason(&error))?;
        let mut stream = ssh::open_forward(
            &handle,
            (&target.0, target.1),
            (IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        )
        .await
        .map_err(|_| ReasonKind::Transport)?;
        if is_http {
            let path = config.health.path.as_deref().unwrap_or("/");
            let request =
                format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
            stream
                .write_all(request.as_bytes())
                .await
                .map_err(|_| ReasonKind::ProbeHttp)?;
            let mut body = Vec::new();
            while body.len() < PROBE_BODY_CAP {
                let mut chunk = [0u8; 2048];
                let read = stream
                    .read(&mut chunk)
                    .await
                    .map_err(|_| ReasonKind::ProbeHttp)?;
                if read == 0 {
                    break;
                }
                body.extend_from_slice(&chunk[..read]);
            }
            let text = String::from_utf8_lossy(&body);
            let status = text
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|code| code.parse::<u16>().ok())
                .unwrap_or(500);
            let expect_ok = config
                .health
                .expect
                .as_deref()
                .map(|needle| text.contains(needle))
                .unwrap_or(true);
            Ok(status < 500 && expect_ok)
        } else {
            let _ = stream.write_all(b"\n").await;
            let mut byte = [0u8; 1];
            match tokio::time::timeout(Duration::from_millis(250), stream.read(&mut byte)).await {
                Ok(Ok(0)) | Ok(Err(_)) => Ok(false),
                Ok(Ok(_)) | Err(_) => Ok(true),
            }
        }
    };
    match work.await {
        Ok(true) => ProbeVerdict::success(),
        Ok(false) => ProbeVerdict::carried(false, is_http),
        Err(reason) => ProbeVerdict::failure(reason),
    }
}

/// Test-only single-half wrapper for the direct divergent-target test.
#[cfg(test)]
pub(super) async fn probe_health_target(
    config: &SuperviseConfig,
    rule: &Rule,
    known_hosts: &KnownHosts,
    cancel: &Cancel,
) -> ProbeVerdict {
    if cancel.is_cancelled() {
        return ProbeVerdict::failure(ReasonKind::Cancelled);
    }
    let target = effective_health_target(config, rule);
    tokio::select! {
        () = cancel.cancelled() => ProbeVerdict::failure(ReasonKind::Cancelled),
        polled = tokio::time::timeout(config.timeout(), target_work(config, rule, known_hosts, target)) => {
            match polled {
                Ok(verdict) => verdict,
                Err(_) => ProbeVerdict::failure(ReasonKind::Timeout),
            }
        }
    }
}

/// ONE poll's two probe halves under ONE `timeout_ms` budget and ONE cancellation `select!`.
/// The two works are joined rather than awaited in sequence, so a stuck far host holds the
/// supervisor for at most one budget — never the 2× that two independent timeouts allowed.
/// Cancellation wins over any in-flight verdict; each verdict carries its own observed reason.
pub(super) async fn probe_both(
    config: &SuperviseConfig,
    rule: &Rule,
    known_hosts: &KnownHosts,
    cancel: &Cancel,
) -> (ProbeVerdict, Option<ProbeVerdict>) {
    let cancelled = ProbeVerdict::failure(ReasonKind::Cancelled);
    if cancel.is_cancelled() {
        return (cancelled, Some(cancelled));
    }
    let target = effective_health_target(config, rule);
    let diverged = target != rule.target;
    let carried = carried_work(config, &rule.listen);
    let dedicated = async {
        if diverged {
            Some(target_work(config, rule, known_hosts, target).await)
        } else {
            None
        }
    };
    tokio::select! {
        () = cancel.cancelled() => (cancelled, Some(cancelled)),
        polled = tokio::time::timeout(config.timeout(), async {
            tokio::join!(carried, dedicated)
        }) => match polled {
            Ok((carried, dedicated)) => (carried, dedicated),
            Err(_) => (
                ProbeVerdict::failure(ReasonKind::Timeout),
                diverged.then(|| ProbeVerdict::failure(ReasonKind::Timeout)),
            ),
        },
    }
}
