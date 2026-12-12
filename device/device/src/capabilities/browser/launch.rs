//! Launching Chrome: discovery, probing, retries and the per-launch bookkeeping.
//!
//! Split out of `capabilities::browser` as a pure move; the parent keeps the constants,
//! the error types and the tool dispatch, and imports these helpers back.

use super::*;

/// Whether the operator asked for the visible, user-session browser.
pub(super) fn visible_by_request() -> bool {
    visible_from(std::env::var_os("SUMMRISE_BROWSER_VISIBLE").as_deref())
}

/// Whether the operator asked to run Chrome without its OS sandbox.
///
/// Chrome's Linux sandbox needs an unprivileged user namespace or a setuid helper. A host that
/// allows neither (Ubuntu 24.04 restricts unprivileged namespaces through AppArmor) aborts the
/// browser before its DevTools endpoint answers, and no readiness bound can help. Dropping the
/// sandbox lowers the browser's isolation, so it is an explicit operator choice and the default
/// stays sandboxed.
fn no_sandbox_by_request() -> bool {
    visible_from(std::env::var_os("SUMMRISE_CHROME_NO_SANDBOX").as_deref())
}

/// The flag's value as a decision: set and not "0" means yes, absent means headless.
pub(super) fn visible_from(value: Option<&std::ffi::OsStr>) -> bool {
    match value {
        Some(value) => value != "0",
        None => false,
    }
}

/// One launch attempt: a fresh profile, a port this capability chose, and Chrome answering it.
/// Launch the browser the logged-in user will see, through the per-user helper.
///
/// `None` when there is no helper this boot, when the helper has not registered yet, or when it could
/// not start the browser — the caller then starts the service's own headless browser, which is the
/// fallback the contract promises. The helper answers as soon as Chrome is spawned; the readiness
/// wait is the same one a service launch uses.
pub(super) async fn launch_in_the_user_session(readiness_timeout_ms: u64) -> Option<Browser> {
    let helper = crate::helper::current()?;
    let helper_port = helper.port()?;
    let port = free_port().ok()?;
    let http = reqwest::Client::new();
    let answer = http
        .post(format!("http://127.0.0.1:{helper_port}/launch"))
        .bearer_auth(helper.token())
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(format!("{{\"port\":{port}}}"))
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .ok()?;
    if !answer.status().is_success() {
        return None;
    }
    let text = answer.text().await.ok()?;
    let body: Value = serde_json::from_str(&text).ok()?;
    if body.get("ok").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let browser_ws = probe_browser_ws(&http, None, port, Path::new(""), readiness_timeout_ms)
        .await
        .ok()?;
    Some(Browser {
        port,
        browser_ws,
        child: None,
        profile: PathBuf::new(),
        http,
        socket: None,
    })
}

/// Whether the executable is `chrome-headless-shell`, which is already headless and rejects the
/// flag that asks a full Chrome to become headless. The Unix pack has no `.exe`; both are the same
/// binary under different names.
pub(super) fn is_headless_shell(executable: &Path) -> bool {
    executable
        .file_name()
        .map(|name| {
            name.to_string_lossy()
                .to_ascii_lowercase()
                .trim_end_matches(".exe")
                == "chrome-headless-shell"
        })
        .unwrap_or(false)
}

pub(super) async fn launch_once(
    executable: &Path,
    profiles: &Path,
    readiness_timeout_ms: u64,
) -> Result<Browser, (LaunchOutcome, BrowserError)> {
    let profile = profiles.join(profile_name());
    fs::create_dir_all(&profile)
        .map_err(|error| (LaunchOutcome::Other, BrowserError::Io(error)))?;

    // Chrome's stderr goes to a file in the profile: a launch that fails can then say why, and a
    // pipe would have to be drained or Chrome would block on a full one. The file lives exactly as
    // long as the profile directory (removed on Drop or on a failed attempt).
    let stderr_log = fs::File::create(profile.join(CHROME_STDERR))
        .map_err(|error| (LaunchOutcome::Other, BrowserError::Io(error)))?;
    let port = free_port().map_err(|error| (LaunchOutcome::Other, BrowserError::Io(error)))?;

    // The pack is `chrome-headless-shell`, which is already headless and rejects the flag that asks
    // a full Chrome to become headless. The other flags are shared.
    let headless_shell = is_headless_shell(executable);
    let mut command = Command::new(executable);
    if !headless_shell {
        command.arg("--headless=new");
    }
    command
        // A headless window with no size lays a page out at the browser default (~764x485 in the
        // field), so the console showed a narrow page scaled into a wide panel. 1280x800 is the
        // viewport a desktop browser would give it; the console draws the frame at its own scale.
        .arg("--window-size=1280,800")
        .arg("--force-device-scale-factor=1")
        .arg(format!("--remote-debugging-port={port}"))
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-gpu");
    if no_sandbox_by_request() {
        command.arg("--no-sandbox");
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_log));

    // The ownership is the launched tree's: a process group on Unix, a kill-on-close job on
    // Windows. Chrome's renderers and helpers inherit either one, which is what makes "the browser
    // dies with the app" true even when a renderer outlives the browser process.
    let mut child = match OwnedChild::spawn(command) {
        Ok(child) => child,
        Err(error) => {
            let _ = fs::remove_dir_all(&profile);
            return Err((
                LaunchOutcome::Other,
                BrowserError::Spawn {
                    path: executable.display().to_string(),
                    message: error.to_string(),
                },
            ));
        }
    };

    let http = reqwest::Client::new();
    match probe_browser_ws(
        &http,
        Some(&mut child),
        port,
        &profile,
        readiness_timeout_ms,
    )
    .await
    {
        Ok(browser_ws) => Ok(Browser {
            port,
            browser_ws,
            child: Some(child),
            profile,
            http,
            socket: None,
        }),
        Err(failure) => {
            // A failed attempt is still a process and a profile this capability started; neither
            // may outlive the error. Dropping the owner kills the tree and reaps the child.
            drop(child);
            let _ = fs::remove_dir_all(&profile);
            Err(failure)
        }
    }
}

/// A free loopback port: bind `127.0.0.1:0`, read what the OS chose, then release it.
///
/// The release is what makes this a hint rather than a reservation: another process can take the
/// port before Chrome binds it, which Chrome reports as a bind failure and [`next_action`] retries.
fn free_port() -> io::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    listener.local_addr().map(|address| address.port())
}

/// Ask `GET /json/version` once; `Some(body)` only when it answered 200 with JSON.
async fn probe_version(http: &reqwest::Client, url: &str) -> Option<Value> {
    let response = http.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.bytes().await.ok()?;
    serde_json::from_slice(&body).ok()
}

/// Probe `GET /json/version` until Chrome names its browser endpoint, or the attempt fails.
async fn probe_browser_ws(
    http: &reqwest::Client,
    mut child: Option<&mut OwnedChild>,
    port: u16,
    profile: &Path,
    timeout_ms: u64,
) -> Result<String, (LaunchOutcome, BrowserError)> {
    let url = format!("http://127.0.0.1:{port}/json/version");
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if let Some(child) = child.as_deref_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let bind_failure = looks_like_bind_failure(&read_tail(
                        &profile.join(CHROME_STDERR),
                        STDERR_TAIL_BYTES,
                    ));
                    let outcome = if bind_failure {
                        LaunchOutcome::BindFailure
                    } else {
                        LaunchOutcome::Exited
                    };
                    return Err((
                        outcome,
                        BrowserError::Launch(format!(
                            "chrome exited with {status} before it answered {url}; {}",
                            stderr_note(profile)
                        )),
                    ));
                }
                Ok(None) => {}
                Err(error) => return Err((LaunchOutcome::Other, BrowserError::Io(error))),
            }
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err((
                LaunchOutcome::Timeout,
                BrowserError::Launch(format!(
                    "chrome did not answer {url} within {timeout_ms} ms; {}",
                    match child.as_deref_mut() {
                        Some(child) => launch_diagnosis(child, profile),
                        None => "the browser was started by the per-user helper".to_owned(),
                    }
                )),
            ));
        }

        if let Ok(Some(body)) = tokio::time::timeout(
            remaining.min(Duration::from_millis(PROBE_REQUEST_TIMEOUT_MS)),
            probe_version(http, &url),
        )
        .await
        {
            if let Some(endpoint) = body.get("webSocketDebuggerUrl").and_then(Value::as_str) {
                if browser_endpoint(endpoint, port) {
                    return Ok(endpoint.to_owned());
                }
                return Err((
                    LaunchOutcome::Malformed,
                    BrowserError::Launch(format!(
                        "chrome answered {url} with an unexpected webSocketDebuggerUrl: {endpoint}; {}",
                        stderr_note(profile)
                    )),
                ));
            }
        }

        tokio::time::sleep(Duration::from_millis(PROBE_INTERVAL_MS).min(remaining)).await;
    }
}

/// Whether `endpoint` is the browser WebSocket endpoint of the port this attempt chose.
fn browser_endpoint(endpoint: &str, port: u16) -> bool {
    let Some(rest) = endpoint.strip_prefix("ws://") else {
        return false;
    };
    let Some((host, path)) = rest.split_once('/') else {
        return false;
    };
    (host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}"))
        && path.starts_with("devtools/browser/")
        && path.len() > "devtools/browser/".len()
}

/// Whether Chrome's stderr says it could not bind the port this attempt chose.
///
/// The wording differs by platform and version (`bind() failed`, the POSIX and WinSock "address in
/// use" sentences); any of them means the gap between [`free_port`] and Chrome's bind was lost.
pub(super) fn looks_like_bind_failure(stderr: &str) -> bool {
    let stderr = stderr.to_ascii_lowercase();
    [
        "bind() failed",
        "address already in use",
        "only one usage of each socket address",
        "cannot start http server for devtools",
    ]
    .iter()
    .any(|needle| stderr.contains(needle))
}

/// Why one launch attempt failed; only a lost port is worth another attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LaunchOutcome {
    /// Chrome could not bind the chosen port (another process took it in the gap).
    BindFailure,
    /// Chrome exited for another reason before it answered.
    Exited,
    /// Chrome stayed alive but did not answer within the readiness bound.
    Timeout,
    /// Chrome answered with an endpoint this capability cannot use.
    Malformed,
    /// The attempt failed before a browser existed (spawn, profile, port).
    Other,
}

/// What the launch loop does after an attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LaunchAction {
    /// Try again with this attempt number, a new port and a new profile.
    Retry(u8),
    /// Return the attempt's error.
    Fail,
}

/// Retry only a bind collision, and only while attempts remain.
pub(super) fn next_action(outcome: LaunchOutcome, attempt: u8) -> LaunchAction {
    if outcome == LaunchOutcome::BindFailure && attempt < MAX_LAUNCH_ATTEMPTS {
        LaunchAction::Retry(attempt + 1)
    } else {
        LaunchAction::Fail
    }
}

/// The last `max` bytes of a file, flattened so one refusal stays one line.
fn read_tail(path: &Path, max: u64) -> String {
    let Ok(mut file) = fs::File::open(path) else {
        return String::new();
    };
    let length = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
    if length > max && file.seek(SeekFrom::Start(length - max)).is_err() {
        return String::new();
    }
    let mut bytes = Vec::new();
    if file.take(max).read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&bytes)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Chrome's stderr tail for a launch-failure message, or that it wrote nothing.
fn stderr_note(profile: &Path) -> String {
    let tail = read_tail(&profile.join(CHROME_STDERR), STDERR_TAIL_BYTES);
    if tail.is_empty() {
        "no stderr output".to_owned()
    } else {
        format!("stderr tail: {tail}")
    }
}

/// Whether the child is alive (and its status if not), plus its stderr tail.
///
/// A launch refusal that says only "timed out" leaves the reader guessing. This distinguishes "the
/// process is still running" from a crash, and quotes what Chrome wrote.
fn launch_diagnosis(child: &mut OwnedChild, profile: &Path) -> String {
    let state = match child.try_wait() {
        Ok(None) => "chrome is still running".to_owned(),
        Ok(Some(status)) => format!("chrome exited with {status}"),
        Err(error) => format!("chrome's status could not be read: {error}"),
    };
    format!("{state}; {}", stderr_note(profile))
}

/// Keep at most `max` bytes of `text`, on a character boundary, with an ellipsis when cut.
pub(super) fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}
