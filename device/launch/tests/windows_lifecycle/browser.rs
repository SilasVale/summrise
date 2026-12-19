//! The browser round-trip: the same installed app, a real headless Chrome driven over `/mcp`.

use super::*;

/// The Chrome the app will launch, or a panic naming every path that was searched.
///
/// The app discovers Chrome itself (`SUMMRISE_CHROME`, then the conventional Windows paths), so this
/// checks the same list before the first browser call: a missing browser is a failed lane with the
/// search in its message, never a skip. The environment variable is read, not set — the launcher
/// started earlier inherited it, so setting it here could disagree with the process under test.
fn require_chrome() -> PathBuf {
    let configured = std::env::var_os("SUMMRISE_CHROME").map(PathBuf::from);
    if let Some(path) = configured.as_ref().filter(|path| path.is_file()) {
        return path.clone();
    }
    for candidate in WIN_CHROME_CANDIDATES {
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return path;
        }
    }
    let configured = configured.as_ref().map_or_else(
        || "SUMMRISE_CHROME is not set".to_owned(),
        |path| format!("SUMMRISE_CHROME={}", path.display()),
    );
    let looked = WIN_CHROME_CANDIDATES
        .iter()
        .map(|path| format!("  {path}"))
        .collect::<Vec<_>>()
        .join("\n");
    panic!(
        "the Windows lifecycle needs a real Chrome for its browser section, and the app \
         discovers it from the same list: {configured} names no file. Looked at:\n{looked}\n\
         The runner installs Chrome at {}; set SUMMRISE_CHROME for another executable. \
         This lane does not skip.",
        WIN_CHROME_CANDIDATES[0]
    )
}

/// The pids of `chrome.exe` processes whose command line names `profile`.
///
/// The MCP surface exposes no pid, and `browser.list` would start a *second* browser after a
/// `shutdown` (the registry is lazy by design), so the "process gone" proof has to come from
/// Windows. The needle is this fixture's unique profile directory, so another test's Chrome — or
/// the operator's — cannot match. A check that cannot run is a failure, not a skip.
fn chrome_processes_naming(profile: &Path) -> Vec<u32> {
    let powershell = system32(r"WindowsPowerShell\v1.0\powershell.exe");
    let script = "$ErrorActionPreference = 'Stop'; \
                  Get-CimInstance Win32_Process -Filter \"Name = 'chrome.exe'\" | \
                  Where-Object { $_.CommandLine -and \
                  $_.CommandLine.Contains($env:SUMMRISE_CHROME_PROFILE) } | \
                  ForEach-Object { $_.ProcessId }";
    let output = Command::new(&powershell)
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("SUMMRISE_CHROME_PROFILE", profile)
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|error| panic!("cannot run {}: {error}", powershell.display()));
    assert!(
        output.status.success(),
        "the process check failed; {} exited with {}:\n{}",
        powershell.display(),
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .map(|pid| {
            pid.parse::<u32>()
                .unwrap_or_else(|_| panic!("the process check printed {pid:?}, not a pid"))
        })
        .collect()
}

/// Wait until no Chrome process names `profile`; returns the pids left at the deadline.
fn wait_for_chrome_exit(profile: &Path, timeout: Duration) -> Vec<u32> {
    let deadline = Instant::now() + timeout;
    loop {
        let left = chrome_processes_naming(profile);
        if left.is_empty() || Instant::now() >= deadline {
            return left;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The value of one standard-base64 alphabet character.
fn base64_value(byte: u8) -> u8 {
    match byte {
        b'A'..=b'Z' => byte - b'A',
        b'a'..=b'z' => byte - b'a' + 26,
        b'0'..=b'9' => byte - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("the screenshot is not standard base64: {:?}", byte as char),
    }
}

/// The first `bytes` bytes a standard base64 string decodes to.
///
/// The lane asserts the decoded PNG magic rather than a matching base64 prefix, so a wrong
/// encoding cannot pass by sharing a constant with the encoder.
fn base64_prefix(data: &str, bytes: usize) -> Vec<u8> {
    let mut decoded = Vec::with_capacity(bytes);
    for chunk in data.as_bytes().chunks(4) {
        if decoded.len() >= bytes {
            break;
        }
        assert_eq!(chunk.len(), 4, "base64 is whole four-character groups");
        let group = (u32::from(base64_value(chunk[0])) << 18)
            | (u32::from(base64_value(chunk[1])) << 12)
            | (u32::from(base64_value(chunk[2])) << 6)
            | u32::from(base64_value(chunk[3]));
        decoded.push((group >> 16) as u8);
        decoded.push((group >> 8) as u8);
        decoded.push(group as u8);
    }
    decoded.truncate(bytes);
    decoded
}

/// The `page` targets in a `browser.list` answer. Chrome also lists component background pages, so
/// counting every entry would count something the client did not open.
fn listed_pages(targets: &Value) -> Vec<&Value> {
    targets
        .as_array()
        .unwrap_or_else(|| panic!("browser.list returns an array of targets: {targets}"))
        .iter()
        .filter(|target| target["type"] == "page")
        .collect()
}

/// Drive the browser capability through the installed app's `/mcp`: start the real Chrome, list its
/// single page, open a `data:` document, read its title back, navigate it to `about:blank` and read
/// `location.href`, capture a PNG, close the tab, and shut the browser down. The lane opts the
/// install credential into the full profile for `browser.shutdown` (full-only management); the
/// browser verbs themselves ride the Task API.
///
/// The process check is the lane's because no MCP verb exposes the pid (see
/// [`chrome_processes_naming`]). It runs before `shutdown` to prove it can see the browser, and
/// after it to prove shutdown left nothing behind — the same evidence the Linux capability tests
/// read from `/proc`.
pub(crate) fn mcp_browser_round_trip(fixture: &Fixture) {
    let chrome = require_chrome();
    let profile = fixture.data.join("chrome-profile");
    let audited_before = audit_lines(&fixture.data.join("events.jsonl")).len();

    let config = StreamableHttpClientTransportConfig::with_uri(format!(
        "http://127.0.0.1:{}/mcp",
        fixture.port
    ))
    .auth_header(fixture.token.clone());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build the browser client's runtime");
    let url = format!("data:text/html,<title>{BROWSER_TITLE}</title>");

    runtime.block_on(async {
        let client = ()
            .serve(StreamableHttpClientTransport::from_config(config))
            .await
            .expect("rmcp's client completes the MCP handshake with the installed app");

        // `browser.shutdown` is full-only management and is never advertised on the default core
        // profile. Opt the install credential into `full` through the local page's same-origin
        // Access route so this lane can stop the browser it started; `txn.*` and `browser.cast`
        // stay hidden and refused in both profiles.
        let origin = format!("http://127.0.0.1:{}", fixture.port);
        let (status, body) = http_post_json(
            fixture.port,
            "/api/local/clients/profile",
            &origin,
            &json!({ "client_key": "install", "profile": "full" }).to_string(),
        )
        .expect("POST /api/local/clients/profile answers");
        assert_eq!(status, 200, "opt the install credential into full: {body}");
        let switched: Value = serde_json::from_str(&body).expect("the profile switch is JSON");
        assert_eq!(
            switched,
            json!({ "client_key": "install", "tools_profile": "full" }),
            "the profile switch answers the pinned shape"
        );

        // Every machine call needs working context: the Task API is the AI client's language. The
        // client begins its task and the following bare calls ride its current task; `txn` is
        // internal machinery and is never named by an AI caller.
        let begun = client
            .call_tool(
                CallToolRequestParams::new("task.begin")
                    .with_arguments(call_arguments(json!({ "title": "the browser round trip" }))),
            )
            .await
            .expect("task.begin is answered");
        assert_eq!(begun.is_error, Some(false), "task.begin opened: {begun:?}");
        let begun = tool_json(&begun);
        assert!(
            begun["task_id"]
                .as_str()
                .is_some_and(|id| id.starts_with("task-")),
            "task.begin answers a task id: {begun}"
        );

        // A fresh headless Chrome has one page target. Chrome may also list component background
        // pages; those are not tabs and the tab count ignores them.
        let listed = client
            .call_tool(CallToolRequestParams::new("browser.list"))
            .await
            .expect("browser.list is answered");
        assert_eq!(
            listed.is_error,
            Some(false),
            "browser.list starts {} and lists its page: {listed:?}",
            chrome.display()
        );
        let targets = tool_json(&listed);
        let pages = listed_pages(&targets);
        assert_eq!(
            pages.len(),
            1,
            "a fresh headless Chrome lists one page target: {targets}"
        );
        let startup_page = pages[0]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("the startup page has a target id: {targets}"))
            .to_owned();
        assert!(!startup_page.is_empty(), "the target id is not empty");

        let opened = client
            .call_tool(
                CallToolRequestParams::new("browser.open")
                    .with_arguments(call_arguments(json!({ "url": url }))),
            )
            .await
            .expect("browser.open is answered");
        assert_eq!(
            opened.is_error,
            Some(false),
            "browser.open loaded a data: document: {opened:?}"
        );
        let opened = tool_json(&opened);
        assert_eq!(
            opened["url"].as_str(),
            Some(url.as_str()),
            "open reports the URL it loaded: {opened}"
        );
        let target = opened["target"]
            .as_str()
            .unwrap_or_else(|| panic!("open returned a target id: {opened}"))
            .to_owned();
        assert!(!target.is_empty(), "the opened target id is not empty");
        assert_ne!(target, startup_page, "the opened tab is a new target");

        // The tab count reflects the open: the startup page plus the document just opened.
        let listed = client
            .call_tool(CallToolRequestParams::new("browser.list"))
            .await
            .expect("browser.list is answered");
        assert_eq!(
            listed.is_error,
            Some(false),
            "browser.list after open: {listed:?}"
        );
        let targets = tool_json(&listed);
        let pages = listed_pages(&targets);
        assert_eq!(
            pages.len(),
            2,
            "the opened tab joins the startup page: {targets}"
        );
        assert!(
            pages
                .iter()
                .any(|page| page["id"].as_str() == Some(target.as_str())),
            "the opened target is listed: {targets}"
        );

        let evaluated = client
            .call_tool(
                CallToolRequestParams::new("browser.eval").with_arguments(call_arguments(json!({
                    "target": target,
                    "expression": "document.title",
                }))),
            )
            .await
            .expect("browser.eval is answered");
        assert_eq!(
            evaluated.is_error,
            Some(false),
            "browser.eval read the title: {evaluated:?}"
        );
        let title = tool_json(&evaluated);
        assert_eq!(title["type"].as_str(), Some("string"), "{title}");
        assert_eq!(
            title["value"].as_str(),
            Some(BROWSER_TITLE),
            "open waited for the document whose title this is: {title}"
        );

        let navigated = client
            .call_tool(
                CallToolRequestParams::new("browser.navigate").with_arguments(call_arguments(
                    json!({ "target": target, "url": "about:blank" }),
                )),
            )
            .await
            .expect("browser.navigate is answered");
        assert_eq!(
            navigated.is_error,
            Some(false),
            "browser.navigate reached about:blank: {navigated:?}"
        );
        let navigated = tool_json(&navigated);
        assert_eq!(navigated["navigated"], true, "{navigated}");
        assert_eq!(
            navigated["url"].as_str(),
            Some("about:blank"),
            "{navigated}"
        );

        let evaluated = client
            .call_tool(
                CallToolRequestParams::new("browser.eval").with_arguments(call_arguments(json!({
                    "target": target,
                    "expression": "location.href",
                }))),
            )
            .await
            .expect("browser.eval is answered");
        assert_eq!(
            evaluated.is_error,
            Some(false),
            "browser.eval read the new URL: {evaluated:?}"
        );
        let href = tool_json(&evaluated);
        assert_eq!(
            href["value"].as_str(),
            Some("about:blank"),
            "navigate committed before eval ran: {href}"
        );

        let captured = client
            .call_tool(
                CallToolRequestParams::new("browser.screenshot")
                    .with_arguments(call_arguments(json!({ "target": target }))),
            )
            .await
            .expect("browser.screenshot is answered");
        assert_eq!(
            captured.is_error,
            Some(false),
            "browser.screenshot captured the page: {captured:?}"
        );
        let captured = tool_json(&captured);
        assert_eq!(captured["format"].as_str(), Some("png"), "{captured}");
        let data = captured["data"]
            .as_str()
            .unwrap_or_else(|| panic!("the screenshot carries base64 data: {captured}"));
        assert!(!data.is_empty(), "the screenshot is not empty");
        assert_eq!(
            base64_prefix(data, 4),
            vec![0x89, b'P', b'N', b'G'],
            "the base64 decodes to the PNG signature; it starts {:?}",
            &data[..data.len().min(24)]
        );
        assert!(
            captured["bytes"].as_u64().unwrap_or(0) > 100,
            "a real screenshot is more than 100 bytes: {captured}"
        );

        let closed = client
            .call_tool(
                CallToolRequestParams::new("browser.close")
                    .with_arguments(call_arguments(json!({ "target": target }))),
            )
            .await
            .expect("browser.close is answered");
        assert_eq!(
            closed.is_error,
            Some(false),
            "browser.close closed the tab: {closed:?}"
        );
        assert_eq!(tool_json(&closed)["closed"], true, "the close succeeded");

        // Chrome's target list can lag the close by a moment; wait for the target to disappear and
        // for the startup page to be the only page left.
        let deadline = Instant::now() + BROWSER_CLOSE_TIMEOUT;
        loop {
            let listed = client
                .call_tool(CallToolRequestParams::new("browser.list"))
                .await
                .expect("browser.list is answered");
            assert_eq!(
                listed.is_error,
                Some(false),
                "browser.list after close: {listed:?}"
            );
            let targets = tool_json(&listed);
            let pages = listed_pages(&targets);
            if pages.len() == 1
                && !pages
                    .iter()
                    .any(|page| page["id"].as_str() == Some(target.as_str()))
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the closed target is gone from browser.list within {}s: {targets}",
                BROWSER_CLOSE_TIMEOUT.as_secs()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        // Before stopping it, prove the process check can see the browser: a shutdown that "leaves
        // nothing" must not pass by watching for something that was never found in the first place.
        let running = chrome_processes_naming(&profile);
        assert!(
            !running.is_empty(),
            "the process check finds the Chrome the app started for {}; running pids: {running:?}",
            profile.display()
        );

        let stopped = client
            .call_tool(
                CallToolRequestParams::new("browser.shutdown")
                    .with_arguments(call_arguments(json!({}))),
            )
            .await
            .expect("browser.shutdown is answered");
        assert_eq!(
            stopped.is_error,
            Some(false),
            "browser.shutdown stopped the browser: {stopped:?}"
        );
        assert_eq!(
            tool_json(&stopped)["stopped"],
            true,
            "shutdown reports it stopped a running browser"
        );

        client
            .cancel()
            .await
            .expect("the MCP client closes cleanly");
    });

    // `shutdown` drops the browser, which kills and reaps it; a renderer can outlive that by a
    // moment, so wait rather than sample once.
    let left = wait_for_chrome_exit(&profile, BROWSER_STOP_TIMEOUT);
    assert!(
        left.is_empty(),
        "browser.shutdown leaves no chrome.exe naming {}; still running: {left:?}",
        profile.display()
    );

    let lines = audit_lines(&fixture.data.join("events.jsonl"));
    let added = lines.get(audited_before..).unwrap_or_else(|| {
        panic!(
            "the audit file kept the earlier lines: {} lines, expected at least {audited_before}",
            lines.len()
        )
    });
    for tool in [
        "task.begin",
        "browser.list",
        "browser.open",
        "browser.eval",
        "browser.navigate",
        "browser.screenshot",
        "browser.close",
        "browser.shutdown",
    ] {
        assert_audited(added, tool);
    }
}
