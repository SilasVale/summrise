//! Session operations: opening pages and driving them over CDP, plus the supervisor loop
//! that drains and recovers the one managed browser.
//!
//! Extracted from `broker.rs`; the HTTP handlers and the startup path reach these through
//! the parent module's re-exports, so their paths and behavior are unchanged.

use super::*;

pub(super) async fn open_session(inner: &mut Inner, owner: Option<&str>) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    // Contexts are LRU-bounded: the oldest is disposed, not the new one refused. One-off reads
    // share the ceiling, so they cannot push the browser past MAX_CONTEXTS.
    // A one-off read cannot be evicted (its caller is still waiting), so refuse instead of
    // exceeding the ceiling. Long-lived sessions are LRU-evicted below.
    if inner.oneoff > 0 && !context_fits(inner.contexts_in_use()) {
        return Err(ApiError::limit("the browser context ceiling is full"));
    }
    let at_limit = !context_fits(inner.sessions.len());
    if at_limit {
        eprintln!("browse: context limit {MAX_CONTEXTS} reached; evicting the oldest session");
    }
    let session = new_page(inner, request_timeout(None), owner).await?;
    let capability = session.capability.clone();
    let id = session.id.clone();
    let evicted = push_lru(&mut inner.sessions, session, MAX_CONTEXTS);
    if let Some(old) = evicted {
        let cdp = inner
            .cdp
            .as_mut()
            .expect("ensure_chrome establishes a CDP connection");
        let _ = cdp.close_target(&old.target, Duration::from_secs(2)).await;
        let _ = cdp
            .dispose_context(&old.context, Duration::from_secs(2))
            .await;
    }
    Ok(Json(json!({ "session": id, "capability": capability })))
}

pub(super) async fn navigate_session(
    inner: &mut Inner,
    sid: &str,
    caller: &Caller,
    url: &str,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid, caller)?;
    let cdp = inner
        .cdp
        .as_mut()
        .expect("ensure_chrome establishes a CDP connection");
    let navigation = cdp.navigate(&session.connection, url, timeout).await?;
    if navigation.download {
        return Err(ApiError::bad(
            "download_refused",
            "the navigation turned into a download",
        ));
    }
    wait_ready(cdp, &session.connection, timeout, None).await?;
    refuse_download(cdp)?;
    // Use the post-navigation URL, not the requested one: redirects are policy-relevant too.
    let final_url = final_url(cdp, &session.connection, timeout).await?;
    let title = scrub(&eval_string(cdp, &session.connection, "document.title", timeout).await?);
    let status = if navigation.error.is_some() { 0 } else { 200 };
    Ok(Json(json!({
        "url": final_url,
        "title": title,
        "status": status,
        "untrusted": true,
    })))
}

pub(super) async fn snapshot_session(
    inner: &mut Inner,
    sid: &str,
    caller: &Caller,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid, caller)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    let nodes = cdp.ax_tree(&session.connection, timeout).await?;
    let url = final_url(cdp, &session.connection, timeout).await?;
    let title = scrub(&eval_string(cdp, &session.connection, "document.title", timeout).await?);
    let (nodes, truncated) = truncate_nodes(nodes, MAX_RESPONSE_BYTES);
    Ok(Json(json!({
        "url": url,
        "title": title,
        "nodes": nodes,
        "truncated": truncated,
        "sensitive": true,
        "untrusted": true,
    })))
}

pub(super) async fn click_session(
    inner: &mut Inner,
    sid: &str,
    caller: &Caller,
    reference: &str,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid, caller)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    let spot = cdp
        .box_for_ref(&session.connection, reference, timeout)
        .await?;
    cdp.click(&session.connection, spot, timeout).await?;
    refuse_download(cdp)?;
    // A click can be a main-frame navigation; apply the same final-URL policy.
    final_url(cdp, &session.connection, timeout).await?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn type_session(
    inner: &mut Inner,
    sid: &str,
    caller: &Caller,
    request: &TypeRequest,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid, caller)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    cdp.type_text(
        &session.connection,
        &request.reference,
        &request.text,
        request.submit.unwrap_or(false),
        timeout,
    )
    .await?;
    refuse_download(cdp)?;
    Ok(Json(json!({ "ok": true })))
}

pub(super) async fn eval_session(
    inner: &mut Inner,
    sid: &str,
    caller: &Caller,
    expr: &str,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid, caller)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    let evaluated = cdp.evaluate(&session.connection, expr, timeout).await?;
    let mut value = scrub_value(&evaluated.value);
    let mut truncated = false;
    if value.to_string().len() > MAX_RESPONSE_BYTES {
        let (text, cut) = truncate_str(&value.to_string(), MAX_RESPONSE_BYTES);
        truncated = cut;
        value = Value::String(text);
    }
    Ok(Json(json!({
        "value": value,
        "kind": evaluated.kind,
        "truncated": truncated,
        "sensitive": true,
        "untrusted": true,
    })))
}

pub(super) async fn screenshot_session(
    inner: &mut Inner,
    sid: &str,
    caller: &Caller,
    timeout: Duration,
) -> ApiResult<Json<Value>> {
    inner.ensure_chrome().await?;
    let session = session_clone(inner, sid, caller)?;
    let cdp = inner.cdp.as_mut().expect("a CDP connection exists");
    let png = cdp.screenshot(&session.connection, timeout).await?;
    let (png, png_cut) = cap_base64(&png, MAX_SCREENSHOT_BYTES);
    let mut response = json!({
        "png_b64": png,
        "screenshot_truncated": png_cut,
        "sensitive": true,
    });
    fit_wire(&mut response);
    Ok(Json(response))
}

fn session_clone(inner: &Inner, sid: &str, caller: &Caller) -> ApiResult<Session> {
    inner
        .authorized_session(sid, caller)
        .cloned()
        .ok_or_else(|| ApiError::not_found("session_not_found", "no such session"))
}

/// Create a context and its one page. A session can hold at most `MAX_PAGES_PER_CONTEXT` pages.
pub(super) async fn new_page(
    inner: &mut Inner,
    timeout: Duration,
    owner: Option<&str>,
) -> ApiResult<Session> {
    let cdp = inner
        .cdp
        .as_mut()
        .expect("ensure_chrome establishes a CDP connection");
    let context = cdp.create_browser_context(timeout).await?;
    let target = cdp
        .create_target("about:blank", Some(&context), timeout)
        .await?;
    let connection = cdp.attach(&target, timeout).await?;
    // Deny before the first navigation. A download event can never be a legitimate tool result.
    cdp.deny_downloads(&connection, timeout).await?;
    inner.next_session += 1;
    let pages = 1;
    if !page_fits(pages) {
        // Defensive: the per-context contract is one page per session today. A future change that
        // adds a second page would hit the cap here rather than silently exceeding it.
        let _ = cdp.close_target(&target, Duration::from_secs(2)).await;
        let _ = cdp.dispose_context(&context, Duration::from_secs(2)).await;
        return Err(ApiError::limit("a context cannot hold more than 2 pages"));
    }
    let mut entropy = [0u8; 32];
    OsRng.fill_bytes(&mut entropy);
    let capability = entropy
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(Session {
        id: format!("s-{}-{:016x}", std::process::id(), random_u64()),
        context,
        target,
        connection,
        pages,
        capability,
        owner: owner.map(str::to_owned),
    })
}

pub(super) async fn dispose_page(inner: &mut Inner, session: &Session) {
    if let Some(cdp) = inner.cdp.as_mut() {
        let _ = cdp
            .close_target(&session.target, Duration::from_secs(2))
            .await;
        let _ = cdp
            .dispose_context(&session.context, Duration::from_secs(2))
            .await;
    }
}

/// The pure deadline decision the supervisor applies on every tick. Keeping it side-effect-free
/// lets the paused-clock tests assert the 60 s idle and 15 min hard edges directly.
pub(super) fn drain_reason(inner: &Inner, now: Instant) -> Option<&'static str> {
    if matches!(
        inner.lifecycle,
        Lifecycle::Draining | Lifecycle::Stopped | Lifecycle::Failed
    ) {
        return None;
    }
    if now >= inner.hard_deadline {
        return Some("hard_lifetime");
    }
    if inner.idle() && inner.idle_deadline.is_some_and(|deadline| now >= deadline) {
        return Some("idle_timeout");
    }
    None
}

/// A recovered browser owns none of the sessions/contexts created against the dead process.
/// Clearing them also re-arms the idle timer, so recovery cannot leave a permanently-live broker.
pub(super) fn recover_browser(inner: &mut Inner) {
    inner.sessions.clear();
    inner.oneoff = 0;
    inner.lifecycle = Lifecycle::Serving;
    inner.idle_deadline = None;
    inner.settle_idle();
}

/// The supervisor: idle, hard lifetime, and the single crash retry, all on tokio's clock so a
/// paused test can advance time without sleeping.
pub(super) async fn supervise(
    shared: Arc<Mutex<Inner>>,
    stopping: watch::Sender<bool>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let reason = loop {
        tokio::select! {
            _ = tick.tick() => {}
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow_and_update() {
                    break "shutdown";
                }
            }
        }
        let mut inner = shared.lock().await;
        if matches!(
            inner.lifecycle,
            Lifecycle::Draining | Lifecycle::Stopped | Lifecycle::Failed
        ) {
            continue;
        }
        let now = Instant::now();
        if let Some(reason) = drain_reason(&inner, now) {
            break reason;
        }
        let crashed = inner
            .chrome
            .as_mut()
            .is_some_and(|chrome| matches!(chrome.child.try_wait(), Ok(Some(_))));
        if crashed {
            if inner.crash_retries < CRASH_RETRIES {
                inner.crash_retries += 1;
                inner.chrome = None;
                inner.cdp = None;
                inner.lifecycle = Lifecycle::Recovering;
                match inner.ensure_chrome().await {
                    Ok(()) => {
                        // Every context and session belonged to the dead browser. Leaving them
                        // behind would keep `idle()` false forever and hand stale ids to callers.
                        recover_browser(&mut inner);
                    }
                    Err(error) => {
                        inner.fail("browser_crashed", error.message);
                        break "browser_crashed";
                    }
                }
            } else {
                inner.fail("browser_crashed", "the browser exited a second time");
                break "browser_crashed";
            }
        }
    };
    let mut inner = shared.lock().await;
    inner.begin_drain(reason);
    let _ = stopping.send(true);
}
