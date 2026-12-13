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
