//! One-off reads: the bounded L1 context/page path and the CDP helpers it shares with
//! the session operations (readiness wait, string evaluation, accessibility-node capping).
//!
//! Extracted from `broker.rs`; the parent imports the moved helpers, so the handlers
//! and the session path call the same functions as before.

use super::*;

/// The L1 read: one bounded, throwaway context/page. Every post-`new_page` error path still
/// disposes the target and context; a one-off counts against the same ceiling as sessions.
pub(super) async fn read_once(
    inner: &mut Inner,
    request: &ReadRequest,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    if !context_fits(inner.contexts_in_use()) {
        return Err(ApiError::limit("the browser context ceiling is full"));
    }
    inner.oneoff += 1;
    let mut lease: Option<Session> = None;
    let result = async {
        let session = new_page(inner, timeout, None).await?;
        lease = Some(session.clone());
        let cdp = inner
            .cdp
            .as_mut()
            .expect("ensure_chrome establishes a CDP connection");
        let navigation = cdp
            .navigate(&session.connection, &request.url, timeout)
            .await?;
        if navigation.download || navigation.error.is_some() {
            // A download (or a navigation error) is never a successful body.
            return Err(ApiError::bad(
                if navigation.download {
                    "download_refused"
                } else {
                    "navigation_failed"
                },
                "navigation did not produce a page",
            ));
        }
        wait_ready(
            cdp,
            &session.connection,
            timeout,
            request.wait_until.as_deref(),
        )
        .await?;
        refuse_download(cdp)?;
        let final_url = final_url(cdp, &session.connection, timeout).await?;
        let title = scrub(&eval_string(cdp, &session.connection, "document.title", timeout).await?);
        let text = scrub(
            &eval_string(
                cdp,
                &session.connection,
                "document.body ? document.body.innerText : ''",
                timeout,
            )
            .await?,
        );
        let nodes = cdp.ax_tree(&session.connection, timeout).await?;

        let (text, text_cut) = truncate_str(&text, MAX_RESPONSE_BYTES);
        let (nodes, nodes_cut) = truncate_nodes(nodes, MAX_RESPONSE_BYTES);
        let mut response = json!({
            "url": final_url,
            "title": title,
            "text": text,
            "snapshot": nodes,
            "truncated": text_cut || nodes_cut,
            "sensitive": true,
            "untrusted": true,
        });
        if request.screenshot.unwrap_or(false) {
            let png = cdp.screenshot(&session.connection, timeout).await?;
            let (png, png_cut) = cap_base64(&png, MAX_SCREENSHOT_BYTES);
            let cut = response["truncated"].as_bool().unwrap_or(false) || png_cut;
            response["screenshot_b64"] = Value::String(png);
            response["screenshot_truncated"] = Value::Bool(png_cut);
            response["truncated"] = Value::Bool(cut);
            response["sensitive"] = Value::Bool(true);
        }
        fit_wire(&mut response);
        Ok(response)
    }
    .await;
    if let Some(session) = lease.as_ref() {
        dispose_page(inner, session).await;
    }
    inner.oneoff = inner.oneoff.saturating_sub(1);
    result.map(Json)
}

pub(super) async fn wait_ready(
    cdp: &mut CdpClient,
    session: &str,
    timeout: Duration,
    wait_until: Option<&str>,
) -> Result<(), CdpError> {
    let deadline = Instant::now() + timeout;
    loop {
        let state = eval_string(cdp, session, "document.readyState", timeout).await?;
        if state == "complete" {
            break;
        }
        if Instant::now() >= deadline {
            // Design §4: stop the loader before the caller closes the target.
            let _ = cdp.stop_loading(session, Duration::from_secs(1)).await;
            return Err(CdpError::Timeout {
                method: "Page.navigate".to_owned(),
                timeout_ms: timeout.as_millis() as u64,
            });
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if wait_until == Some("networkidle") {
        let quiet = Duration::from_millis(250);
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .min(quiet);
        if !remaining.is_zero() {
            tokio::time::sleep(remaining).await;
        }
    }
    Ok(())
}

pub(super) async fn eval_string(
    cdp: &mut CdpClient,
    session: &str,
    expression: &str,
    timeout: Duration,
) -> Result<String, CdpError> {
    let evaluated = cdp.evaluate(session, expression, timeout).await?;
    Ok(evaluated
        .value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_default())
}

pub(super) fn truncate_nodes(nodes: Vec<AxNode>, max_bytes: usize) -> (Vec<Value>, bool) {
    let mut kept = Vec::new();
    let mut bytes = 0;
    let mut truncated = false;
    for node in nodes {
        let value = json!({
            "role": scrub(&node.role),
            "name": scrub(&node.name),
            "value": node.value.as_deref().map(scrub),
            "ref": node.reference,
            "box": node.box_.map(|spot| json!({
                "x": spot.x, "y": spot.y, "width": spot.width, "height": spot.height,
            })),
        });
        let size = value.to_string().len();
        if bytes + size > max_bytes {
            truncated = true;
            break;
        }
        bytes += size;
        kept.push(value);
    }
    (kept, truncated)
}

/// A navigation that becomes a download is a refusal. `Page.setDownloadBehavior(deny)` already
/// stops the file from being written; this rejects the tool call as well.
pub(super) fn refuse_download(cdp: &CdpClient) -> ApiResult<()> {
    if cdp.download_seen() {
        Err(ApiError::bad(
            "download_refused",
            "the navigation turned into a download",
        ))
    } else {
        Ok(())
    }
}

/// Re-check the final main-frame URL after every navigation: a redirect to `file:`, `data:`,
/// `chrome:`, `devtools:` or `javascript:` must not reach a client as a successful read.
pub(super) async fn final_url(
    cdp: &mut CdpClient,
    session: &str,
    timeout: Duration,
) -> ApiResult<String> {
    let raw = eval_string(cdp, session, "location.href", timeout).await?;
    validate_url(&raw)?;
    Ok(scrub(&raw))
}

/// Cap the serialized body so a base64 image plus page text can never cross the MCP 8 MiB cap.
pub(super) fn fit_wire(response: &mut Value) {
    if response.to_string().len() <= MAX_WIRE_BYTES {
        return;
    }
    if response.get("screenshot_b64").is_some() {
        response["screenshot_b64"] = Value::Null;
        response["screenshot_truncated"] = Value::Bool(true);
    }
    response["truncated"] = Value::Bool(true);
}

pub(super) fn random_u64() -> u64 {
    OsRng.next_u64()
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub(super) fn instant_ms(instant: Instant) -> u64 {
    let now = Instant::now();
    match instant.checked_duration_since(now) {
        Some(remaining) => now_ms().saturating_add(remaining.as_millis() as u64),
        None => now_ms().saturating_sub(now.duration_since(instant).as_millis() as u64),
    }
}

/// Working set in MiB. A failure reports 0: health stays renderable on kernels without `statm`.
pub(super) fn rss_mb() -> u64 {
    #[cfg(unix)]
    {
        if let Ok(statm) = fs::read_to_string("/proc/self/statm") {
            if let Some(pages) = statm
                .split_whitespace()
                .nth(1)
                .and_then(|v| v.parse::<u64>().ok())
            {
                return pages.saturating_mul(4096) / (1024 * 1024);
            }
        }
    }
    0
}
