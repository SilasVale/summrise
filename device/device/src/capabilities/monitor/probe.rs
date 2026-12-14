//! The probe side: the HTTP client and URL, target normalization and construction, the sample
//! ring and its summary, and the two clock helpers.
//!
//! Split from `monitor.rs` (third cut, first half). `super::*` brings the parent imports and
//! the model.

use super::*;

/// How much of an HTTP body is searched for `expect`.
///
/// A real page's marker is in the head; the cap keeps a target streaming gigabytes from making the
/// prober the problem.
pub(crate) const HTTP_BODY_CAP: usize = 256 * 1024;
/// Build the HTTP probe's one client. `None` is a broken TLS/HTTP stack, not a per-target fact;
/// the error is reported once and every HTTP probe is then DOWN with no fabricated status.
pub(crate) fn http_client(limits: Limits) -> Option<reqwest::Client> {
    match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_millis(limits.http_timeout_ms))
        .build()
    {
        Ok(client) => Some(client),
        Err(error) => {
            eprintln!(
                "summrise-device: the monitor's HTTP client could not be built ({error}); \
                 http targets will probe as down"
            );
            None
        }
    }
}

pub(crate) fn http_url(target: &Target) -> String {
    let host = if target.host.contains(':') {
        format!("[{}]", target.host)
    } else {
        target.host.clone()
    };
    let path = target.path.as_deref().unwrap_or("/");
    format!("http://{host}:{}{path}", target.port)
}

/// Shape a validated target from the caller's arguments and the registry's limits.
pub(crate) fn target_from_spec(spec: TargetSpec, limits: Limits) -> Result<Target, MonitorError> {
    let host = normalize_host(&spec.host)?;
    if spec.port == 0 {
        return Err(MonitorError::InvalidPort { port: spec.port });
    }
    if spec.interval_ms < limits.min_interval_ms {
        return Err(MonitorError::IntervalTooShort {
            interval_ms: spec.interval_ms,
            min: limits.min_interval_ms,
        });
    }
    let expect = spec
        .expect
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let (path, expect) = match spec.kind {
        Kind::Http => (Some(normalize_path(spec.path.as_deref())?), expect),
        Kind::Tcp => {
            let has_path = spec
                .path
                .as_deref()
                .is_some_and(|path| !path.trim().is_empty());
            if has_path || expect.is_some() {
                return Err(MonitorError::TcpTakesNoPath);
            }
            (None, None)
        }
    };
    Ok(Target {
        id: target_id(&host, spec.port, path.as_deref()),
        kind: spec.kind,
        host,
        port: spec.port,
        path,
        expect,
        interval_ms: spec.interval_ms,
    })
}

fn normalize_host(text: &str) -> Result<String, MonitorError> {
    let text = text.trim();
    let host = text
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(text);
    if host.is_empty() {
        return Err(MonitorError::EmptyHost);
    }
    if host.chars().any(char::is_whitespace)
        || host.contains(['/', '?', '#', '@', '[', ']'])
        || (host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err())
    {
        return Err(MonitorError::InvalidHost);
    }
    Ok(host.to_owned())
}

fn normalize_path(path: Option<&str>) -> Result<String, MonitorError> {
    let path = path.unwrap_or("").trim();
    let path = if path.is_empty() {
        "/".to_owned()
    } else if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    if path.chars().any(char::is_whitespace) {
        return Err(MonitorError::InvalidPath);
    }
    Ok(path)
}

/// `host:port`, plus the path for an HTTP target; lowercased and stripped of characters that would
/// make an id ambiguous, so adding the same watch twice is the same watch.
fn target_id(host: &str, port: u16, path: Option<&str>) -> String {
    let mut host: String = host
        .trim()
        .to_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | ':') {
                character
            } else {
                '_'
            }
        })
        .collect();
    if host.is_empty() {
        host = "target".to_owned();
    }
    if host.contains(':') && !host.starts_with('[') {
        host = format!("[{host}]");
    }
    match path.filter(|path| !path.is_empty()) {
        Some(path) => {
            let path = if path.starts_with('/') {
                path.to_owned()
            } else {
                format!("/{path}")
            };
            format!("{host}:{port}{path}")
        }
        None => format!("{host}:{port}"),
    }
}

pub(crate) fn push_sample(samples: &mut VecDeque<Sample>, sample: Sample) {
    samples.push_back(sample);
    while samples.len() > SAMPLE_CAP {
        samples.pop_front();
    }
}

pub(crate) fn summarize(samples: &VecDeque<Sample>) -> Summary {
    let Some(newest) = samples.back() else {
        return Summary::default();
    };
    let total = samples.len();
    let up = samples.iter().filter(|sample| sample.ok).count();
    let up_pct = ((up as f64 / total as f64) * 100.0).round() as u64;

    // `since_ms` is the stamp of the OLDEST probe in the current run of identical states: walking
    // back from the newest until the state differs is when the state began.
    let mut since_ms = newest.ts;
    for sample in samples.iter().rev() {
        if sample.ok != newest.ok {
            break;
        }
        since_ms = sample.ts;
    }

    let mut drops = 0;
    let mut previous: Option<bool> = None;
    for sample in samples {
        if previous == Some(true) && !sample.ok {
            drops += 1;
        }
        previous = Some(sample.ok);
    }

    Summary {
        up_now: Some(newest.ok),
        since_ms: Some(since_ms),
        up_pct: Some(up_pct),
        drops: Some(drops),
        last_status: newest.status,
    }
}
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
}
