//! One launched Chrome process and the targets it hosts.
//!
//! Split out of `capabilities::browser` as a pure move; the parent keeps the launch
//! helpers and the registry, and imports `Browser` back.

use super::*;

/// One headless Chrome process and the browser endpoint it is listening on.
pub(super) struct Browser {
    pub(super) port: u16,
    /// The browser endpoint Chrome named in `/json/version`, e.g.
    /// `ws://127.0.0.1:<port>/devtools/browser/<uuid>`.
    pub(super) browser_ws: String,
    /// `None` when the browser was launched by the per-user helper: this process did not start it, so
    /// it must not kill it. The helper owns that browser and replaces it on the next launch. When
    /// this app started the browser, the type owns its whole tree (a process group on Unix, a
    /// kill-on-close Job Object on Windows), so a device restart cannot leave it behind.
    pub(super) child: Option<OwnedChild>,
    /// This launch's private profile directory; `Drop` removes it after killing the browser.
    /// The profile directory this capability created, or empty for a helper-launched browser (the
    /// helper owns that directory, in the user's `LocalAppData`).
    pub(super) profile: PathBuf,
    pub(super) http: reqwest::Client,
    /// The browser endpoint connection, opened on the first target command.
    pub(super) socket: Option<CdpClient>,
}

impl Browser {
    /// Start Chrome under `data`'s profile and wait for its DevTools endpoint.
    ///
    /// A launch is attempted with a port this capability chose; if Chrome exits because that port
    /// was taken in the gap, [`next_action`] retries with a new port and profile, up to
    /// [`MAX_LAUNCH_ATTEMPTS`]. Any other failure is returned from its attempt.
    pub(super) async fn launch(
        data: &Path,
        chrome: Option<&Path>,
        managed: Option<&Path>,
        readiness_timeout_ms: u64,
        allow_user_session: bool,
    ) -> Result<Browser, BrowserError> {
        // **HEADLESS UNLESS SOMEONE ASKED TO WATCH — AND CONFIGURED WHAT TO WATCH WITH.** The
        // user-session browser is the one the person at the machine can see and whose profile has
        // their cookies, which is why it is never chosen automatically: it opens windows on their
        // desktop, needs an unlocked session, and lets pages read their signed-in state. Visible
        // mode is an explicit opt-in (`SUMMRISE_BROWSER_VISIBLE`) that also requires an explicitly
        // configured executable (`SUMMRISE_CHROME` / `SUMMRISE_BROWSER_PATH`); the helper never
        // discovers an installed browser. Without both, the managed headless pack serves every
        // call. If the helper cannot start the configured browser, the headless path below is still
        // there: the feature degrades, it does not fail.
        if allow_user_session && visible_by_request() && configured_browser().is_some() {
            if let Some(browser) = launch_in_the_user_session(readiness_timeout_ms).await {
                return Ok(browser);
            }
        }
        let executable = match chrome {
            Some(path) => path.to_owned(),
            None => resolve_chrome(managed)?,
        };
        // A killed device leaves its Chrome (and the profile lock) behind. Every launch gets its
        // own directory so an old lock can never wedge this one; the sweep runs before this
        // launch's directory exists, so it can never delete the one about to be created.
        let profiles = data.join("chrome-profile");
        fs::create_dir_all(&profiles).map_err(BrowserError::Io)?;
        sweep_profiles(&profiles);

        let mut attempt = 1;
        loop {
            match launch_once(&executable, &profiles, readiness_timeout_ms).await {
                Ok(browser) => return Ok(browser),
                Err((outcome, error)) => match next_action(outcome, attempt) {
                    LaunchAction::Fail => return Err(error),
                    LaunchAction::Retry(next) => attempt = next,
                },
            }
        }
    }

    /// Whether the browser process is still running; `try_wait` also reaps an exited child.
    pub(super) fn alive(&mut self) -> bool {
        match self.child.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            // A helper-launched browser outlives this process's handle on it; the next command says
            // whether it is still there.
            None => true,
        }
    }

    /// The targets Chrome reports over HTTP, in Chrome's order.
    pub(super) async fn targets(&self) -> Result<Vec<TargetEntry>, BrowserError> {
        let url = format!("http://127.0.0.1:{}/json/list", self.port);
        let read = async {
            let response =
                self.http
                    .get(&url)
                    .send()
                    .await
                    .map_err(|error| BrowserError::Http {
                        status: None,
                        message: error.to_string(),
                    })?;
            let status = response.status();
            let body = response.text().await.map_err(|error| BrowserError::Http {
                status: Some(status.as_u16()),
                message: error.to_string(),
            })?;
            if !status.is_success() {
                return Err(BrowserError::Http {
                    status: Some(status.as_u16()),
                    message: "the target list was refused".to_owned(),
                });
            }
            Ok(body)
        };

        let body = tokio::time::timeout(Duration::from_millis(COMMAND_TIMEOUT_MS), read)
            .await
            .map_err(|_| BrowserError::Timeout {
                method: "GET /json/list",
                timeout_ms: COMMAND_TIMEOUT_MS,
            })??;
        if body.len() > MAX_TARGET_LIST_BYTES {
            return Err(BrowserError::ResponseTooLarge {
                bytes: body.len(),
                max: MAX_TARGET_LIST_BYTES,
            });
        }
        serde_json::from_str(&body).map_err(|error| BrowserError::Http {
            status: None,
            message: format!("the target list is not JSON: {error}"),
        })
    }

    /// Send one browser-scoped command, opening the browser endpoint on first use.
    async fn browser_command(
        &mut self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, BrowserError> {
        if self.socket.is_none() {
            self.socket = Some(CdpClient::connect(&self.browser_ws).await?);
        }
        self.socket
            .as_mut()
            .expect("the browser endpoint was just connected")
            .command(method, params)
            .await
    }

    /// Connect to one page target's own endpoint.
    /// The debugger endpoint of one page target, which is what both a command client and a
    /// screencast connect to.
    pub(super) async fn page_url(&mut self, target: &str) -> Result<String, BrowserError> {
        let targets = self.targets().await?;
        let entry = targets
            .iter()
            .find(|entry| {
                entry.id == target && entry.kind == "page" && !entry.web_socket_url.is_empty()
            })
            .ok_or(BrowserError::UnknownTarget)?;
        Ok(entry.web_socket_url.clone())
    }

    async fn page_client(&mut self, target: &str) -> Result<CdpClient, BrowserError> {
        let url = self.page_url(target).await?;
        match CdpClient::connect(&url).await {
            Ok(client) => Ok(client),
            Err(BrowserError::WebSocket { message }) => {
                // `Target.closeTarget` can answer before Chrome's `/json/list` drops the target, and
                // a socket dialled to that torn-down endpoint is answered with HTTP 500. Re-list
                // briefly: when the target is gone the caller's answer is the typed
                // `UnknownTarget`, not a transport failure; a target that stays listed keeps the
                // original WebSocket error.
                for _ in 0..50 {
                    match self.page_url(target).await {
                        Err(BrowserError::UnknownTarget) => {
                            return Err(BrowserError::UnknownTarget)
                        }
                        _ => tokio::time::sleep(Duration::from_millis(20)).await,
                    }
                }
                Err(BrowserError::WebSocket { message })
            }
            Err(error) => Err(error),
        }
    }

    /// Create a tab and wait for its document to be parsed.
    pub(super) async fn open(&mut self, url: &str) -> Result<String, BrowserError> {
        let pages = self
            .targets()
            .await?
            .iter()
            .filter(|target| target.kind == "page")
            .count();
        if pages >= MAX_TABS {
            return Err(BrowserError::TooManyTabs { max: MAX_TABS });
        }

        // Create with about:blank, then navigate through the page endpoint: the commit wait has to
        // be subscribed before the navigation starts (a target created directly at `url` can finish
        // loading before Page.enable runs, and then there would be no event left to wait for).
        let created = self
            .browser_command("Target.createTarget", json!({ "url": "about:blank" }))
            .await?;
        let target = created
            .get("targetId")
            .and_then(Value::as_str)
            .ok_or_else(|| BrowserError::Protocol {
                method: "Target.createTarget",
                message: "the reply names no target".to_owned(),
            })?
            .to_owned();

        match self.load_target(&target, url).await {
            Ok(()) => Ok(target),
            Err(error) => {
                // The tab exists even though its first navigation failed. Leaving it would let a
                // client fill the tab cap with refused opens, so close what this call created.
                let _ = self
                    .browser_command("Target.closeTarget", json!({ "targetId": &target }))
                    .await;
                Err(error)
            }
        }
    }

    /// Navigate one page and wait for the new document to be parsed.
    pub(super) async fn navigate(&mut self, target: &str, url: &str) -> Result<(), BrowserError> {
        self.load_target(target, url).await
    }

    /// Whether a hostname is on a private network, matching the legacy shell's policy: loopback,
    /// `.local`, and RFC1918 / link-local IPv4. The public internet is never in this set.
    fn is_private_host(hostname: &str) -> bool {
        let host = hostname.trim().to_ascii_lowercase();
        if host.is_empty() {
            return false;
        }
        if host == "localhost" || host == "::1" || host == "[::1]" {
            return true;
        }
        if host.ends_with(".local") || host.ends_with(".local.") {
            return true;
        }
        let parts: Vec<&str> = host.split('.').collect();
        if parts.len() != 4 {
            return false;
        }
        let mut octets = [0u8; 4];
        for (index, part) in parts.iter().enumerate() {
            if part.is_empty() || part.len() > 3 || !part.bytes().all(|byte| byte.is_ascii_digit())
            {
                return false;
            }
            let Ok(value) = part.parse::<u16>() else {
                return false;
            };
            if value > 255 {
                return false;
            }
            octets[index] = value as u8;
        }
        let [first, second, _, _] = octets;
        first == 10
            || (first == 172 && (16..=31).contains(&second))
            || (first == 192 && second == 168)
            || first == 127
            || (first == 169 && second == 254)
    }

    /// Whether this URL may bypass certificate validation: `http`/`https` on a private host only.
    pub(super) fn cert_bypass_allowed(url: &str) -> bool {
        let Ok(parsed) = reqwest::Url::parse(url) else {
            return false;
        };
        if parsed.scheme() != "http" && parsed.scheme() != "https" {
            return false;
        }
        Self::is_private_host(parsed.host_str().unwrap_or(""))
    }

    /// Load `url` in `target` and return once the new document has finished parsing.
    ///
    /// `Page.navigate` returns when the navigation is *started*, not when it lands, and a
    /// `Page.loadEventFired` carries nothing that ties it to a navigation — the target's previous
    /// document can still fire one. The commit event does identify its navigation:
    /// `Page.frameNavigated` names the frame, the document loader and the URL, and the `loaderId`
    /// `Page.navigate` returned survives redirects. A same-document navigation is reported as
    /// `Page.navigatedWithinDocument`.
    ///
    /// A commit only means the document exists: a parser waiting on a script has not reached the
    /// title yet, so an evaluation immediately after the commit can still read `""` (measured on
    /// the Windows lane). This therefore polls `document.readyState` after the commit until it is
    /// `interactive` (markup parsed, title available) or `complete`, every [`READY_STATE_POLL_MS`],
    /// all within the same deadline.
    ///
    /// The wait ends on the first of:
    /// - this navigation's main frame committing (matching loader, or the requested URL), then the
    ///   document reaching a parsed ready state: return;
    /// - the main frame committing Chrome's error page (`chrome-error://`) for this loader or URL:
    ///   a typed refusal;
    /// - the deadline (commit or parsing): a typed refusal naming the URL. A reply that already
    ///   carries `errorText` (an unsafe or refused port, an unreachable host) is refused before any
    ///   wait.
    async fn load_target(&mut self, target: &str, url: &str) -> Result<(), BrowserError> {
        let mut page = self.page_client(target).await?;
        page.command("Page.enable", json!({})).await?;
        // Chrome validates every certificate by default. A lab device on a private network (an
        // OpenWrt-style ONT, a router UI) ships a self-signed certificate; the legacy agent
        // bypassed certificate errors for private hosts only, and the public internet kept full
        // validation. Do the same per navigation, so a public page in the same tab is validated
        // again immediately.
        let ignore = Self::cert_bypass_allowed(url);
        let _ = page.command("Security.enable", json!({})).await;
        page.command(
            "Security.setIgnoreCertificateErrors",
            json!({ "ignore": ignore }),
        )
        .await?;
        let navigation = page.command("Page.navigate", json!({ "url": url })).await?;

        if let Some(message) = navigation.get("errorText").and_then(Value::as_str) {
            return Err(navigation_error(url, message));
        }
        // A download has no document to wait for.
        if navigation.get("isDownload").and_then(Value::as_bool) == Some(true) {
            return Ok(());
        }

        let frame_id = navigation.get("frameId").and_then(Value::as_str);
        let loader_id = navigation.get("loaderId").and_then(Value::as_str);
        let deadline = Instant::now() + Duration::from_millis(COMMAND_TIMEOUT_MS);
        loop {
            let event = match page
                .wait_for_event(
                    &["Page.frameNavigated", "Page.navigatedWithinDocument"],
                    deadline,
                )
                .await
            {
                Ok(event) => event,
                Err(BrowserError::Timeout { .. }) => {
                    return Err(navigation_error(
                        url,
                        &format!("no document committed within {COMMAND_TIMEOUT_MS} ms"),
                    ))
                }
                Err(error) => return Err(error),
            };
            match commit_of(&event, frame_id, loader_id, url) {
                Commit::Document => return wait_for_ready_state(&mut page, deadline, url).await,
                Commit::ErrorPage => {
                    return Err(navigation_error(
                        url,
                        "the browser committed its error page",
                    ))
                }
                Commit::Other => {}
            }
        }
    }

    /// Evaluate one expression in the page's current document.
    pub(super) async fn eval(
        &mut self,
        target: &str,
        expression: &str,
    ) -> Result<EvalValue, BrowserError> {
        let mut page = self.page_client(target).await?;
        let reply = page
            .command(
                "Runtime.evaluate",
                json!({ "expression": expression, "returnByValue": true }),
            )
            .await?;

        if let Some(exception) = reply.get("exceptionDetails") {
            let message = exception
                .get("exception")
                .and_then(|exception| exception.get("description"))
                .and_then(Value::as_str)
                .or_else(|| exception.get("text").and_then(Value::as_str))
                .unwrap_or("the expression threw");
            return Err(BrowserError::Eval {
                message: truncate(message, MAX_ERROR_BYTES),
            });
        }

        let result = reply.get("result").cloned().unwrap_or(Value::Null);
        let bytes = result.to_string().len();
        if bytes > EVAL_MAX_BYTES {
            return Err(BrowserError::ResultTooLarge {
                bytes,
                max: EVAL_MAX_BYTES,
            });
        }
        Ok(EvalValue {
            kind: result
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            value: result.get("value").cloned(),
        })
    }

    /// Click the first element matching `selector` in `target`, as a real mouse press and release
    /// at the element's centre.
    ///
    /// The element is waited for up to `wait_ms`: while it is missing or not visible/interactable
    /// the page is re-probed every [`ELEMENT_POLL_MS`]. A selector that is not valid CSS is refused
    /// at once; a match that never becomes actionable answers `element_not_interactable`; a
    /// selector that never matches answers `element_not_found`. The page is scrolled so the
    /// element's centre is in the viewport before dispatch. Navigation is not waited for.
    pub(super) async fn click(
        &mut self,
        target: &str,
        selector: &str,
        button: MouseButton,
        wait_ms: u64,
    ) -> Result<(f64, f64), BrowserError> {
        let mut page = self.page_client(target).await?;
        let state = wait_for_selector(&mut page, selector, wait_ms, ProbeKind::Click).await?;
        match probe_state(&state) {
            ProbeState::Ready => {}
            ProbeState::Missing => {
                return Err(BrowserError::ElementNotFound {
                    selector: selector_echo(selector),
                })
            }
            ProbeState::NotInteractable => {
                return Err(BrowserError::ElementNotInteractable {
                    selector: selector_echo(selector),
                })
            }
            ProbeState::NotEditable => {
                return Err(BrowserError::ElementNotInteractable {
                    selector: selector_echo(selector),
                })
            }
            ProbeState::Invalid => {
                return Err(BrowserError::SelectorInvalid {
                    selector: selector_echo(selector),
                })
            }
        }
        let x = state
            .get("x")
            .and_then(Value::as_f64)
            .ok_or_else(|| BrowserError::Protocol {
                method: "Runtime.evaluate",
                message: "the click probe answered no coordinates".to_owned(),
            })?;
        let y = state
            .get("y")
            .and_then(Value::as_f64)
            .ok_or_else(|| BrowserError::Protocol {
                method: "Runtime.evaluate",
                message: "the click probe answered no coordinates".to_owned(),
            })?;
        let (name, mask) = button.cdp();
        page.command(
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseMoved", "x": x, "y": y }),
        )
        .await?;
        page.command(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mousePressed",
                "x": x,
                "y": y,
                "button": name,
                "buttons": mask,
                "clickCount": 1,
            }),
        )
        .await?;
        page.command(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseReleased",
                "x": x,
                "y": y,
                "button": name,
                "buttons": 0,
                "clickCount": 1,
            }),
        )
        .await?;
        tokio::time::sleep(Duration::from_millis(ACTION_SETTLE_MS)).await;
        Ok((x, y))
    }

    /// Focus the first element matching `selector` in `target`, replace its selected content with
    /// `text`, and send Enter when `submit` is true.
    ///
    /// Matching and readiness follow [`Self::click`]; an element that matches but is not a text
    /// input, textarea or contenteditable answers `element_not_editable` at once and a hidden or
    /// disabled element never becomes actionable (`element_not_interactable`). Text is inserted
    /// through CDP `Input.insertText` so pages and frameworks receive native input events; empty
    /// text clears the selected content with Backspace. The typed text is never returned in a
    /// result or an error.
    pub(super) async fn type_text(
        &mut self,
        target: &str,
        selector: &str,
        text: &str,
        submit: bool,
        wait_ms: u64,
    ) -> Result<(), BrowserError> {
        let mut page = self.page_client(target).await?;
        let state = wait_for_selector(&mut page, selector, wait_ms, ProbeKind::Type).await?;
        match probe_state(&state) {
            ProbeState::Ready => {}
            ProbeState::Missing => {
                return Err(BrowserError::ElementNotFound {
                    selector: selector_echo(selector),
                })
            }
            ProbeState::NotInteractable => {
                return Err(BrowserError::ElementNotInteractable {
                    selector: selector_echo(selector),
                })
            }
            ProbeState::NotEditable => {
                return Err(BrowserError::ElementNotEditable {
                    selector: selector_echo(selector),
                })
            }
            ProbeState::Invalid => {
                return Err(BrowserError::SelectorInvalid {
                    selector: selector_echo(selector),
                })
            }
        }
        if text.is_empty() {
            // Replacing the selected content with nothing: Backspace deletes the selection and
            // fires the same native input events a person's key press would.
            press_key(&mut page, "rawKeyDown", "Backspace", "Backspace", 8, None).await?;
            press_key(&mut page, "keyUp", "Backspace", "Backspace", 8, None).await?;
        } else {
            page.command("Input.insertText", json!({ "text": text }))
                .await?;
        }
        if submit {
            press_key(&mut page, "keyDown", "Enter", "Enter", 13, Some("\r")).await?;
            press_key(&mut page, "keyUp", "Enter", "Enter", 13, None).await?;
        }
        tokio::time::sleep(Duration::from_millis(ACTION_SETTLE_MS)).await;
        Ok(())
    }

    /// Capture one page as a base64 PNG.
    pub(super) async fn screenshot(&mut self, target: &str) -> Result<Screenshot, BrowserError> {
        let mut page = self.page_client(target).await?;
        let reply = page
            .command("Page.captureScreenshot", json!({ "format": "png" }))
            .await?;
        let data = reply
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| BrowserError::Protocol {
                method: "Page.captureScreenshot",
                message: "the reply carries no image".to_owned(),
            })?
            .to_owned();

        let bytes = decoded_base64_len(&data);
        if bytes > SCREENSHOT_MAX_BYTES {
            return Err(BrowserError::ScreenshotTooLarge {
                bytes,
                max: SCREENSHOT_MAX_BYTES,
            });
        }
        if !data.starts_with(PNG_BASE64_PREFIX) {
            return Err(BrowserError::Screenshot(
                "Chrome's reply is not a PNG".to_owned(),
            ));
        }
        Ok(Screenshot { data, bytes })
    }

    /// Close one page target.
    pub(super) async fn close(&mut self, target: &str) -> Result<(), BrowserError> {
        // Check first so an unknown id is the typed refusal rather than Chrome's protocol error.
        if !self.targets().await?.iter().any(|entry| entry.id == target) {
            return Err(BrowserError::UnknownTarget);
        }
        let reply = self
            .browser_command("Target.closeTarget", json!({ "targetId": target }))
            .await?;
        if reply.get("success").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err(BrowserError::UnknownTarget)
        }
    }

    /// Close every page target the browser lists; returns how many closes Chrome accepted.
    ///
    /// This is shutdown's first half. A page that opened a Web Serial port releases the handle when
    /// the page is torn down; killing the process releases it too, but only by death, and the
    /// contract here is that the page (not the signal) lets the port go. A tab a tool opened and
    /// never closed is included: shutdown does not depend on the caller remembering it.
    pub(super) async fn close_all_targets(&mut self) -> usize {
        let Ok(targets) = self.targets().await else {
            // The browser is already unanswerable; the kill below is the only remaining action.
            return 0;
        };
        let mut closed = 0;
        for target in targets.into_iter().filter(|entry| entry.kind == "page") {
            let reply = self
                .browser_command("Target.closeTarget", json!({ "targetId": target.id }))
                .await;
            if matches!(
                reply,
                Ok(reply) if reply.get("success").and_then(Value::as_bool) == Some(true)
            ) {
                closed += 1;
            }
        }
        closed
    }
}

/// What the element probe found on one pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProbeState {
    /// Matched, visible, not disabled, and (for typing) editable; the probe scrolled/focused/
    /// selected it and returned the click point where applicable.
    Ready,
    /// No element matches the selector yet.
    Missing,
    /// Matched, but not visible/interactable or disabled.
    NotInteractable,
    /// Matched and visible, but not a text field or contenteditable element.
    NotEditable,
    /// The selector is not valid CSS.
    Invalid,
}

#[derive(Clone, Copy)]
enum ProbeKind {
    Click,
    Type,
}

fn probe_state(state: &Value) -> ProbeState {
    match state.get("state").and_then(Value::as_str) {
        Some("ready") => ProbeState::Ready,
        Some("missing") => ProbeState::Missing,
        Some("not_interactable") => ProbeState::NotInteractable,
        Some("not_editable") => ProbeState::NotEditable,
        _ => ProbeState::Invalid,
    }
}

/// Wait until the selector matches a ready element, the wait ends, or the selector is invalid.
///
/// The probe is a pure in-page read plus `scrollIntoView` (and focus/select for typing); it never
/// mutates page content, so re-probing is safe. Only `missing` and `not_interactable` keep
/// polling: an editing target that matched a non-editable element fails at once, and a selector
/// that is not valid CSS fails at once.
async fn wait_for_selector(
    page: &mut CdpClient,
    selector: &str,
    wait_ms: u64,
    kind: ProbeKind,
) -> Result<Value, BrowserError> {
    let deadline = Instant::now() + Duration::from_millis(wait_ms);
    let expression = match kind {
        ProbeKind::Click => click_probe(selector),
        ProbeKind::Type => type_probe(selector),
    };
    loop {
        let state = evaluate_probe(page, &expression).await?;
        match probe_state(&state) {
            ProbeState::Missing | ProbeState::NotInteractable if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(ELEMENT_POLL_MS)).await;
            }
            _ => return Ok(state),
        }
    }
}

/// Evaluate one probe expression and parse the JSON answer it returns as its string value.
async fn evaluate_probe(page: &mut CdpClient, expression: &str) -> Result<Value, BrowserError> {
    let reply = page
        .command(
            "Runtime.evaluate",
            json!({ "expression": expression, "returnByValue": true }),
        )
        .await?;
    if reply.get("exceptionDetails").is_some() {
        return Err(BrowserError::Protocol {
            method: "Runtime.evaluate",
            message: "the selector probe threw in the page".to_owned(),
        });
    }
    let text = reply
        .get("result")
        .and_then(|result| result.get("value"))
        .and_then(Value::as_str)
        .ok_or_else(|| BrowserError::Protocol {
            method: "Runtime.evaluate",
            message: "the selector probe answered no string".to_owned(),
        })?;
    serde_json::from_str(text).map_err(|error| BrowserError::Protocol {
        method: "Runtime.evaluate",
        message: format!("the selector probe answered non-JSON: {error}"),
    })
}

/// The shared prefix of both probes: the selector as a JSON string literal (so quotes and
/// backslashes cannot break out), the query, visibility and disabled checks.
///
/// The selector was validated for control characters and length on the device before this runs;
/// `querySelector` still decides whether it is valid CSS, which is why it runs inside `try`.
fn probe_prefix(selector: &str) -> String {
    let literal = serde_json::to_string(selector).unwrap_or_else(|_| "\"\"".to_owned());
    format!(
        "(function () {{ \"use strict\"; const selector = {literal}; \
         let el; try {{ el = document.querySelector(selector); }} \
         catch (error) {{ return JSON.stringify({{ state: \"invalid\" }}); }} \
         if (!el) {{ return JSON.stringify({{ state: \"missing\" }}); }} \
         const style = window.getComputedStyle(el); \
         const rect = el.getBoundingClientRect(); \
         const visible = rect.width > 0 && rect.height > 0 && \
           style.display !== \"none\" && style.visibility !== \"hidden\" && \
           style.visibility !== \"collapse\" && style.opacity !== \"0\"; \
         const disabled = el.disabled === true || el.getAttribute(\"aria-disabled\") === \"true\"; \
         if (!visible || disabled) {{ return JSON.stringify({{ state: \"not_interactable\" }}); }} "
    )
}

/// The click readiness probe: scroll the first match into view, then report the centre point of
/// its updated viewport rectangle.
fn click_probe(selector: &str) -> String {
    format!(
        "{} el.scrollIntoView({{ block: \"center\", inline: \"center\" }}); \
         const after = el.getBoundingClientRect(); \
         const x = after.left + after.width / 2; \
         const y = after.top + after.height / 2; \
         if (!(after.width > 0 && after.height > 0) || !Number.isFinite(x) || !Number.isFinite(y)) \
           {{ return JSON.stringify({{ state: \"not_interactable\" }}); }} \
         return JSON.stringify({{ state: \"ready\", x: x, y: y }}); }})()",
        probe_prefix(selector)
    )
}

/// The typing readiness probe: check the first match is an editable text field or
/// contenteditable element, then scroll it into view, focus it and select its content.
fn type_probe(selector: &str) -> String {
    format!(
        "{} const input = el instanceof HTMLInputElement; \
         const textarea = el instanceof HTMLTextAreaElement; \
         const textTypes = [\"text\", \"search\", \"url\", \"tel\", \"email\", \"password\", \"number\"]; \
         const editable = (input && textTypes.includes(el.type)) || textarea || el.isContentEditable === true; \
         if (!editable) {{ return JSON.stringify({{ state: \"not_editable\" }}); }} \
         el.scrollIntoView({{ block: \"center\", inline: \"center\" }}); \
         el.focus(); \
         if (input || textarea) {{ el.select(); }} else {{ \
           const range = document.createRange(); \
           range.selectNodeContents(el); \
           const selection = window.getSelection(); \
           if (selection) {{ selection.removeAllRanges(); selection.addRange(range); }} \
         }} \
         return JSON.stringify({{ state: \"ready\" }}); }})()",
        probe_prefix(selector)
    )
}

/// Dispatch one key event with the virtual-key codes a page's handlers read. `text` is the
/// character a text-producing key (Enter) carries; Backspace has none.
async fn press_key(
    page: &mut CdpClient,
    event_type: &'static str,
    key: &'static str,
    code: &'static str,
    virtual_key: u32,
    text: Option<&'static str>,
) -> Result<(), BrowserError> {
    let mut params = json!({
        "type": event_type,
        "key": key,
        "code": code,
        "windowsVirtualKeyCode": virtual_key,
        "nativeVirtualKeyCode": virtual_key,
    });
    if let Some(text) = text {
        params["text"] = json!(text);
        params["unmodifiedText"] = json!(text);
    }
    page.command("Input.dispatchKeyEvent", params).await?;
    Ok(())
}

impl Drop for Browser {
    fn drop(&mut self) {
        // Dropping the owner is the tree kill: the process group on Unix, the kill-on-close job on
        // Windows. Taking it first means the profile directory is removed after the processes that
        // hold it are gone.
        drop(self.child.take());
        // Best effort: on Windows a renderer that has not finished exiting can still hold a file.
        // A directory this call cannot remove is swept by a later launch. A helper-launched browser
        // has no directory here: its profile belongs to the helper and outlives this process.
        if !self.profile.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.profile);
        }
    }
}
