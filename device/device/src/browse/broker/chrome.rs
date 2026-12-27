//! Chrome resolution and endpoint waiting: which executable the broker launches, with which
//! arguments, and how long it waits for the debugger endpoint to answer.
//!
//! The broker launches the managed pack or an explicitly configured executable
//! (`SUMMRISE_CHROME` / `SUMMRISE_BROWSER_PATH`); it never discovers or falls back to an installed
//! system browser.

use super::*;

/// The explicit configured executable, then the managed pack under `<install>/browser/current`.
///
/// Resolution is shared with the capability's direct CDP path so the two cannot disagree about
/// which browser is the product's, or about a missing/mismatched pack.
pub(super) fn resolve_chrome(install: &Path) -> ApiResult<PathBuf> {
    resolve_chrome_with(
        install,
        crate::capabilities::browser::configured_browser().as_deref(),
    )
}

/// Test-only seam: pin the configured input so a missing-pack test cannot accidentally take the
/// configured branch on a host that has `SUMMRISE_CHROME` set.
#[cfg(test)]
fn resolve_chrome_without_fallback(install: &Path) -> ApiResult<PathBuf> {
    resolve_chrome_with(install, None)
}

fn resolve_chrome_with(install: &Path, configured: Option<&Path>) -> ApiResult<PathBuf> {
    match crate::capabilities::browser::resolve_chrome_with(Some(install), configured) {
        Ok(executable) => Ok(executable),
        Err(crate::capabilities::browser::BrowserError::PackInvalid { reason }) => {
            Err(ApiError::unavailable(
                "browser_pack_invalid",
                "the managed browser pack does not match the pinned release",
            )
            .with_detail(format!(
                "{reason}; reinstall Summrise (the installer bundles {})",
                install.join("browser").join("current").display()
            )))
        }
        Err(_) => Err(ApiError::unavailable(
            "browser_pack_missing",
            "no managed chrome-headless-shell under <install>/browser/current",
        )
        .with_detail(format!(
            "searched {}; the release installer bundles the pack (or set SUMMRISE_CHROME to an explicit executable for development)",
            install.join("browser").join("current").display()
        ))),
    }
}

pub(super) fn chrome_args(executable: &Path, port: u16, profile: &Path) -> Vec<OsString> {
    let mut args = Vec::new();
    // chrome-headless-shell is already headless; full Chrome needs the flag and rejects nothing
    // when it is given. Both spellings are covered by the same test the capability uses.
    let name = executable
        .file_name()
        .map(|value| value.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if !name
        .trim_end_matches(".exe")
        .ends_with("chrome-headless-shell")
    {
        args.push(OsString::from("--headless=new"));
    }
    for flag in [
        format!("--remote-debugging-port={port}"),
        format!("--user-data-dir={}", profile.display()),
        "--window-size=1280,800".to_owned(),
        "--force-device-scale-factor=1".to_owned(),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        "--disable-gpu".to_owned(),
        "--disable-background-networking".to_owned(),
        "--disable-component-update".to_owned(),
        "--disable-default-apps".to_owned(),
        "--mute-audio".to_owned(),
        "--disable-features=Translate,MediaRouter".to_owned(),
    ] {
        args.push(OsString::from(flag));
    }
    // The broker only ever launches its own managed/service browser, never a user's session.
    if cfg!(unix) {
        args.push(OsString::from("--no-sandbox"));
    }
    args
}

pub(super) fn free_port() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

pub(super) async fn wait_for_endpoint(port: u16, timeout: Duration) -> ApiResult<String> {
    // A socket that accepts but never answers must not defeat the readiness budget. Bound both
    // the HTTP client and the whole polling loop, then check the deadline around every await.
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_millis(1_000))
        .timeout(timeout)
        .build()
        .map_err(|error| ApiError::unavailable("browser_launch_failed", error.to_string()))?;
    let url = format!("http://127.0.0.1:{port}/json/version");
    let deadline = Instant::now() + timeout;
    let poll = async {
        loop {
            if let Ok(response) = client.get(&url).send().await {
                if let Ok(bytes) = response.bytes().await {
                    if let Ok(body) = serde_json::from_slice::<Value>(&bytes) {
                        if let Some(endpoint) = body
                            .get("webSocketDebuggerUrl")
                            .and_then(Value::as_str)
                            .filter(|value| !value.is_empty())
                        {
                            return Some(endpoint.to_owned());
                        }
                    }
                }
            }
            if Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(
                Duration::from_millis(25).min(deadline.saturating_duration_since(Instant::now())),
            )
            .await;
        }
    };
    match tokio::time::timeout(timeout, poll).await {
        Ok(Some(endpoint)) => Ok(endpoint),
        _ => Err(ApiError::unavailable(
            "browser_launch_failed",
            "chrome did not open its debugger endpoint in time",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A moved-aside pack must surface one exact code on the broker's JSON error contract. The
    /// no-fallback seam pins the resolver's two environment inputs, so no host Chrome or inherited
    /// override can turn this into a successful browse answer.
    #[tokio::test]
    async fn browse_missing_pack_pins_the_api_error_code() {
        use crate::test_support::TempDir;

        let dir = TempDir::new("pack-missing-code");
        let install = dir.join("install");
        let data = dir.join("data");
        fs::create_dir_all(&install).expect("the install root is creatable");
        fs::create_dir_all(&data).expect("the data root is creatable");

        // Simulate the drill: the managed pack is moved aside, browser/current is gone.
        let aside = install.join("browser").join(".pack-pre-test");
        fs::create_dir_all(&aside).expect("the moved-aside pack is creatable");
        fs::write(aside.join("chrome-headless-shell.exe"), b"not a browser")
            .expect("the moved-aside executable is writable");

        let error = resolve_chrome_without_fallback(&install)
            .expect_err("a missing pack with no fallback is a pack-missing error");
        assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);

        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the error body is readable");
        let value: Value = serde_json::from_slice(&body).expect("the error body is JSON");
        assert_eq!(value["error"]["code"], "browser_pack_missing");
        assert_eq!(value.as_object().expect("an error object").len(), 1);
        assert_eq!(
            value["error"].as_object().expect("an error object").len(),
            3
        );
        assert!(value["error"]["message"]
            .as_str()
            .expect("a message")
            .contains("no managed chrome-headless-shell"));
        assert!(value["error"]["detail"]
            .as_str()
            .expect("a detail")
            .replace('\\', "/")
            .contains("browser/current"));

        // No side effects: no browser launched, no profile staged, no browse answer accepted.
        assert!(!install.join("browser").join("current").exists());
        assert_eq!(fs::read_dir(&data).expect("the data root").count(), 0);
        assert!(aside.join("chrome-headless-shell.exe").is_file());
    }

    /// The 84T drill's F1 at the resolver level: the pack is moved aside while the broker runs,
    /// then restored byte-exactly. Resolution is per call, so the next lookup must see the
    /// restored pack with no process restart, and a genuinely missing pack must keep the exact
    /// `browser_pack_missing` code.
    #[tokio::test]
    async fn browse_restored_pack_is_found_without_a_restart() {
        use crate::test_support::TempDir;

        let dir = TempDir::new("pack-restored");
        let install = dir.join("install");
        let current = install.join("browser").join("current");
        fs::create_dir_all(&install).expect("the install root is creatable");

        // The drill's step 7: the managed pack is moved aside, browser/current is gone.
        let missing = resolve_chrome_without_fallback(&install)
            .expect_err("a missing pack with no fallback is a pack-missing error");
        assert_eq!(missing.code, "browser_pack_missing");
        assert_eq!(missing.status, StatusCode::SERVICE_UNAVAILABLE);

        // The drill's step 11: the whole pack tree is restored. On this Linux suite the restored
        // executable uses the Unix pack name (`chrome-headless-shell`), which the resolver accepts
        // by presence; the pinned `.exe` spelling is digest-checked (see the mismatch test below).
        fs::create_dir_all(&current).expect("the restored pack directory is creatable");
        let executable = current.join("chrome-headless-shell");
        fs::write(&executable, b"not a browser").expect("the restored executable is writable");

        // The drill's step 12 without the restart: the very next lookup resolves the pack.
        assert_eq!(
            resolve_chrome_without_fallback(&install).expect("the restored pack resolves"),
            executable
        );
    }

    /// A file at the pinned Windows executable name that does not match the pin is a distinct
    /// refusal; the broker never launches an unverified pinned pack.
    #[tokio::test]
    async fn browse_mismatched_pinned_pack_reports_the_invalid_code() {
        use crate::test_support::TempDir;

        let dir = TempDir::new("pack-mismatch-code");
        let install = dir.join("install");
        let current = install.join("browser").join("current");
        fs::create_dir_all(&current).expect("the pack directory is creatable");
        fs::write(current.join("chrome-headless-shell.exe"), b"not a browser")
            .expect("the impostor is writable");

        let error = resolve_chrome_without_fallback(&install)
            .expect_err("a mismatched pinned pack is refused");
        assert_eq!(error.code, "browser_pack_invalid");
        assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(error.message.contains("does not match the pinned release"));
    }

    #[tokio::test]
    async fn browse_endpoint_wait_is_bounded_when_the_port_never_answers() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the silent endpoint binds");
        let port = listener.local_addr().expect("bound").port();
        let silent = tokio::spawn(async move {
            let _stream = listener.accept().await.expect("a client arrives");
            tokio::time::sleep(Duration::from_secs(10)).await;
        });
        let started = std::time::Instant::now();
        let result = wait_for_endpoint(port, Duration::from_millis(200)).await;
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
        silent.abort();
    }
}
