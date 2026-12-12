//! The proxy and forward path: who the request is, the origin gate in front of writes, the
//! Access sign-in, and the MCP exchange forwarded over a device channel.
//!
//! Split from `http.rs` as the proxy/forward execution cluster: `proxy_operator`, `origin_gate`,
//! `access_sign_in`, `proxy_reply`, `forward` and `proxy_mcp`. The router in `http.rs` still owns
//! every path registration and the middleware wiring; this module owns the request's identity,
//! the exchange and the reply's translation back to HTTP.

use std::net::IpAddr;
use std::time::Instant;

use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use summrise_core::session_arg;

use super::forwarded::{csrf_origin_ok, secure_cookie, session_cookie};
use super::runs::{run_detail, run_evidence, run_verdict, NO_ERROR_KIND};
use super::workspace;
use super::{
    add_refusal_next_hint, attach_one_shot_ids, audit_device_id, bounded_detail, call_wait,
    close_session_txn, cookie_session, copy_transaction_answer, ensure_registered, error_code,
    error_message, exchange_tagged, failure_for, forget_session_txn, is_poll_read, jsonrpc_error,
    local_workspace, new_session, operator_scope, reply_detail, requested_arguments,
    requested_tool, resolve_device, screen_png, terminal_close_reports_txn_cleanup, tool_failure,
    verify_presented, ApiError, AppState, AuditFacts, CallIdentity, Inner, LiveCall, McpProxy,
    Operator, OperatorSession, TaggedExchange, TaggedFailure, TxnUnavailable,
    PROXY_IDENTITY_HEADER, SESSION_COOKIE, TOOL_REFUSED_STATUS,
};
use crate::audit::Caller;
use crate::channels::{Reply, RequestAuth};
use crate::hex;
use crate::workspace::{PrincipalId, Role};

impl Inner {
    /// The operator the reverse proxy named, when it is the proxy that is asking.
    ///
    /// Both facts are required: the peer address must be exactly the address `--trusted-proxy`
    /// names, and the header must be non-empty. Without the flag this is always `None`, so a console
    /// that was never told to trust a header cannot be talked into trusting one.
    pub(super) fn proxy_operator(
        &self,
        headers: &HeaderMap,
        peer: Option<IpAddr>,
    ) -> Option<Operator> {
        let trusted = self.trusted_proxy?;
        if peer != Some(trusted) {
            return None;
        }
        let login = headers.get(PROXY_IDENTITY_HEADER)?.to_str().ok()?.trim();
        if login.is_empty() {
            return None;
        }
        Some(Operator {
            email: Some(login.to_owned()),
            via: "proxy",
            role: Role::Admin,
            principal: PrincipalId::OWNER,
        })
    }
}

/// CSRF-1: refuse a state-changing request whose ambient credential (the
/// session cookie, a configured Access assertion, or a configured trusted
/// proxy's identity header) arrives without an `Origin` the console expects.
///
/// The full predicate is [`csrf_origin_ok`]; this middleware only reads the
/// entry-principal extension, asks the predicate, and turns a refusal into
/// the console's standard 403 shape plus a denial-log row. It writes no CORS
/// header: a cross-origin page learns nothing but the refusal. Safe methods
/// never reach the predicate's origin half, so `/next` and friends keep
/// today's answers (the login-link source check lives in `login_link`).
pub(super) async fn origin_gate(
    State(app): State<AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let has_entry_principal = request
        .extensions()
        .get::<crate::entry::EntryPrincipal>()
        .is_some();
    if csrf_origin_ok(
        request.method(),
        request.headers(),
        has_entry_principal,
        app.allowed_origins.as_deref(),
        app.access.is_some(),
        app.trusted_proxy.is_some(),
    ) {
        return next.run(request).await;
    }
    let mut response = app
        .refuse(None, ApiError::forbidden("csrf_origin_refused"))
        .await
        .into_response();
    // The gate sits outside the `no_store` layer, so say it here: a refusal is
    // never cacheable, like every other answer this console gives.
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Sign the operator in when Cloudflare Access already identified them.
///
/// The React page reads the Access header on `/session` directly, but `/next` still benefits: an
/// old bookmark arrives at the login-link shim already identified, and this mints the same cookie
/// the shim would otherwise make the browser earn again. The answer sets the cookie for the next
/// request; injecting it rather than redirecting keeps a browser that refuses cookies from
/// looping between the cookie and the page.
///
/// GET `/next` only: a cross-site form POST that the edge happens to authenticate must not be able
/// to mint a session, and the API's bearer tokens are not cookies.
pub(super) async fn access_sign_in(
    State(app): State<AppState>,
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let path = request.uri().path();
    let is_page = request.method() == axum::http::Method::GET && path == "/next";
    if !is_page || cookie_session(&app, request.headers()).is_some() {
        return next.run(request).await;
    }
    let (operator, access) = app.identity(request.headers());
    if operator.map(|operator| operator.via) != Some("access") {
        // A header that was there and did not verify is the case a person cannot see from the
        // page: the card says "did not accept", and this line is what proves the edge delivered
        // anything at all. A header that is absent is not an event — every signed-out visit to a
        // console without Access would write one.
        if access.configured && access.header && access.error.is_some() {
            app.record(
                "auth",
                None,
                StatusCode::UNAUTHORIZED,
                Some("access refused"),
            )
            .await;
        }
        return next.run(request).await;
    }

    let Ok(workspace) = local_workspace(&app) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "The sign-in could not be completed.",
        )
            .into_response();
    };
    let (_session, token) = new_session(
        &app,
        "access",
        &workspace.id,
        Role::Admin,
        PrincipalId::OWNER,
    )
    .await;
    let cookie = format!("{SESSION_COOKIE}={}", hex::encode(&token));
    let combined = match request
        .headers()
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
    {
        Some(existing) => format!("{cookie}; {existing}"),
        None => cookie,
    };
    request.headers_mut().insert(
        header::COOKIE,
        HeaderValue::from_str(&combined).expect("a session cookie is a valid header value"),
    );
    let secure = secure_cookie(&app, request.headers());
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .append(header::SET_COOKIE, session_cookie(&token, secure));
    response
}

/// Forward one MCP exchange to a device and record the authenticated outcome.
///
/// The caller has already checked the device and verified the grant. `invalid_params_status` is the
/// HTTP status a malformed `tools/call` gets: the custom route answers 400, the standard route
/// answers 200 with a JSON-RPC error, and both are the same authorization decision. `filter` is the
/// grant's tool list when the request is `tools/list` on the standard route; the custom route passes
/// `None` and keeps its unfiltered answer. `identity` names whose call it is — the page's own `/mcp`
/// or the terminal stream, against an AI client on `/mcp/:id` or `/mcp/all` — and the permanent
/// token's record id when one authenticated the exchange. Both facts are written on every line and
/// event this function records, except a successful poll: a `poll` read of a screen tool is the
/// console redrawing what it already shows and writes neither, while a failed one writes a `poll`
/// line (no live event) so the table keeps the machine's silence visible without counting it as the
/// AI's failure.
pub(super) async fn proxy_reply(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    identity: CallIdentity<'_>,
    mut request: Value,
    invalid_params_status: StatusCode,
    filter: Option<&[String]>,
) -> Result<Reply, Box<Response>> {
    let audit_id = audit_device_id(device_id);
    let poll = identity.poll;
    // The one `trace.call` this exchange is known by: the frame carries it to the device, the audit
    // line carries it to the record, and the device journal's pair carries it on the machine. A
    // refused or timed-out exchange keeps it too, so a reader can still join the pair that exists.
    let trace = app.channels.mint_trace();
    let started = Instant::now();
    let request_id = request.get("id").cloned().unwrap_or(Value::Null);
    // A stable alias (`runs_exec`) is the same device tool as its dotted name (`runs.exec`).
    // Rewrite it before the permission check, so a grant that names the device tool covers it and
    // the device is asked for a name it declares. An exact name is never rewritten.
    crate::mcp::resolve_tool_alias(&mut request, auth.tools());
    let tool = match requested_tool(&request) {
        Ok(tool) => tool.map(str::to_owned),
        Err(()) => {
            app.record_facts(AuditFacts {
                kind: if poll { "poll" } else { "denied" },
                device_id: audit_id.as_deref(),
                status: invalid_params_status,
                detail: Some("invalid_tool_call"),
                tool: None,
                token_id: identity.token_id,
                caller: Some(identity.caller),
                trace: Some(&trace),
                txn: None,
                machine_seq: None,
            })
            .await;
            return Err(Box::new(jsonrpc_error(
                invalid_params_status,
                request_id,
                -32602,
                "invalid params: tools/call requires params.name",
                None,
            )));
        }
    };
    let is_tools_list = request.get("method").and_then(Value::as_str) == Some("tools/list");
    // The optional capability filter on a `tools/list` is an extension this console answers
    // itself, so it is read and removed here rather than forwarded to a device that does not
    // know it. A malformed filter is the client's error and is answered before the exchange.
    let requested_groups = if is_tools_list {
        match crate::mcp::take_tool_groups(&mut request) {
            Ok(groups) => groups,
            Err(message) => {
                return Err(Box::new(jsonrpc_error(
                    invalid_params_status,
                    request_id,
                    -32602,
                    &message,
                    None,
                )))
            }
        }
    } else {
        None
    };
    // The session this call acts on, read before the frame is tagged and sent. The close's own
    // commit needs it after the request has moved into the exchange.
    let call_session = tool
        .as_deref()
        .and_then(session_arg)
        .and_then(|argument| requested_arguments(&request).get(argument))
        .and_then(Value::as_str)
        .map(str::to_owned);
    // The sentence a person reads, built from the call's own arguments — never a guess. It is made
    // once, before the wait, so every outcome publishes the same description of the same call.
    let sentence = match tool.as_deref() {
        Some(tool) => crate::activity::describe(tool, requested_arguments(&request)),
        None => "Listed the machine's tools".to_owned(),
    };
    let publish_sentence = sentence.clone();
    // What the page shows when the row is opened: the call's own arguments, bounded, plus the run's
    // output tail when there is one. Built once, before the wait, like the sentence.
    let mut evidence = tool
        .as_deref()
        .and_then(|tool| crate::activity::detail(tool, requested_arguments(&request)));

    if let Some(tool) = tool.as_deref() {
        // The one allowlist rule: `*` is a wildcard, as it is on the device, and the control plane
        // is never withheld — a credential that predates `txn.*` must still be able to group work.
        if !summrise_core::auth::permits(auth.tools(), tool) {
            app.record_facts(AuditFacts {
                kind: if poll { "poll" } else { "denied" },
                device_id: audit_id.as_deref(),
                status: StatusCode::FORBIDDEN,
                detail: Some("tool_not_permitted"),
                tool: Some(tool),
                token_id: identity.token_id,
                caller: Some(identity.caller),
                trace: Some(&trace),
                txn: None,
                machine_seq: None,
            })
            .await;
            return Err(Box::new(jsonrpc_error(
                StatusCode::FORBIDDEN,
                request_id,
                -32001,
                &format!(
                    "tool {tool} is not permitted by the presented credential; include it in \
                     the token or grant, then try again"
                ),
                Some(json!({ "tool": tool })),
            )));
        }
    }

    // **ANNOUNCE THE CALL BEFORE THE WAIT.** A run can keep the device five minutes while the proxy
    // gives up at ninety seconds; without this frame the band reads "Quiet" for exactly the call a
    // person most needs to see. The guard clears it on every exit.
    let _running = match tool.as_deref() {
        Some(tool) if !poll => Some(app.start_call(
            identity.caller,
            audit_id.as_deref(),
            tool,
            evidence.as_ref(),
            identity.token_id,
        )),
        _ => None,
    };

    // **A CALL THAT PARKS IS WAITED FOR.** A run blocks on the device for its own timeout (the
    // device's cap is ten minutes) and a read long-polls for its `wait_ms` (capped at thirty
    // seconds), so both bounds follow the argument the client sent: the channel's wait for the
    // answer and the proxy's backstop around it. Without this the console's own thirty-second bound
    // would cut a legal read at exactly the wait the device was allowed to spend. Every other tool
    // keeps `mcp_timeout`, and a device that has not answered in it is one to give up on.
    let wait = call_wait(&request);
    let TaggedExchange {
        answered,
        trace,
        txn: mut row_txn,
        one_shot,
    } = match exchange_tagged(app, device_id, auth, request, wait, identity.auto_txn).await {
        Ok(tagged) => tagged,
        Err(TaggedFailure {
            error: TxnUnavailable::Refused(response),
            ..
        }) => return Err(response),
        Err(TaggedFailure {
            error,
            trace: failed_trace,
            txn: failed_txn,
        }) => match error {
            TxnUnavailable::Timeout => {
                app.publish_work(
                    poll,
                    LiveCall {
                        device_id: audit_id.as_deref(),
                        tool: tool.as_deref(),
                        sentence: &publish_sentence,
                        status: StatusCode::GATEWAY_TIMEOUT,
                        ok: false,
                        detail: "device timeout",
                        ms: started.elapsed().as_millis() as u64,
                        evidence: evidence.clone(),
                        caller: identity.caller,
                        token_id: identity.token_id,
                        trace: Some(&failed_trace),
                        txn: failed_txn.as_deref(),
                        machine_seq: None,
                        error_kind: None,
                        outcome: None,
                    },
                );
                app.record_facts(AuditFacts {
                    kind: if poll { "poll" } else { "denied" },
                    device_id: audit_id.as_deref(),
                    status: StatusCode::GATEWAY_TIMEOUT,
                    detail: Some("device timeout"),
                    tool: tool.as_deref(),
                    token_id: identity.token_id,
                    caller: Some(identity.caller),
                    trace: Some(&failed_trace),
                    txn: failed_txn.as_deref(),
                    machine_seq: None,
                })
                .await;
                return Err(Box::new(
                    ApiError::gateway_timeout("device timeout").into_response(),
                ));
            }
            TxnUnavailable::Link(error) => {
                let now = (app.now)();
                let failure = failure_for(error, app.link_state(device_id, now), now);
                app.publish_work(
                    poll,
                    LiveCall {
                        device_id: audit_id.as_deref(),
                        tool: tool.as_deref(),
                        sentence: &publish_sentence,
                        status: failure.status(),
                        ok: false,
                        detail: failure.detail,
                        ms: started.elapsed().as_millis() as u64,
                        evidence: evidence.clone(),
                        caller: identity.caller,
                        token_id: identity.token_id,
                        trace: Some(&failed_trace),
                        txn: failed_txn.as_deref(),
                        machine_seq: None,
                        error_kind: None,
                        outcome: None,
                    },
                );
                app.record_facts(AuditFacts {
                    kind: if poll { "poll" } else { "denied" },
                    device_id: audit_id.as_deref(),
                    status: failure.status(),
                    detail: Some(failure.detail),
                    tool: tool.as_deref(),
                    token_id: identity.token_id,
                    caller: Some(identity.caller),
                    trace: Some(&failed_trace),
                    txn: failed_txn.as_deref(),
                    machine_seq: None,
                })
                .await;
                return Err(Box::new(failure.into_response()));
            }
            TxnUnavailable::Refused(_) => {
                unreachable!("a refused exchange returned before its trace was used")
            }
        },
    };

    {
        // **THE MACHINE'S OWN POSITION FOR THIS CALL (round 9).** The frame named the outcome
        // half's journal `seq`; the audit line below records it, so the row can be read back
        // from the machine by its own sequence rather than guessed from two clocks.
        let machine_seq = answered.journal_seq;
        let mut reply = answered.reply;
        add_refusal_next_hint(&mut reply, device_id);
        // The implicit session and transaction are the caller's to read back: the result carries
        // their ids beside the run's own facts.
        if let Some(one) = &one_shot {
            attach_one_shot_ids(&mut reply, one);
        }
        // A device answers -32002 when a destructive call's credential did not consent to it.
        // There is no ninety-second hold: the token's consent was the decision, and a call it
        // did not authorize is refused now, with a sentence that says how to authorize it.
        if error_code(&reply) == Some(-32002) {
            if let Reply::Error(error) = &mut reply {
                if let Some(inner) = error.get_mut("error") {
                    inner["message"] = json!(
                            "this token does not allow destructive calls; mint one with destructive consent to run it"
                        );
                }
            }
            app.publish_work(
                poll,
                LiveCall {
                    device_id: audit_id.as_deref(),
                    tool: tool.as_deref(),
                    sentence: &publish_sentence,
                    status: StatusCode::FORBIDDEN,
                    ok: false,
                    detail: "destructive_without_consent",
                    ms: started.elapsed().as_millis() as u64,
                    evidence: evidence.clone(),
                    caller: identity.caller,
                    token_id: identity.token_id,
                    trace: Some(&trace),
                    txn: row_txn.as_deref(),
                    machine_seq,
                    error_kind: None,
                    outcome: None,
                },
            );
            app.record_facts(AuditFacts {
                kind: if poll { "poll" } else { "denied" },
                device_id: audit_id.as_deref(),
                status: StatusCode::FORBIDDEN,
                detail: Some("destructive_without_consent"),
                tool: tool.as_deref(),
                token_id: identity.token_id,
                caller: Some(identity.caller),
                trace: Some(&trace),
                txn: row_txn.as_deref(),
                machine_seq,
            })
            .await;
            return Ok(reply);
        }
        if let (Some(groups), Reply::Result(result)) = (requested_groups.as_deref(), &mut reply) {
            if let Err(message) = crate::mcp::filter_tools_by_groups(result, groups) {
                // A group no tool names is answered in the protocol's own error shape, as the
                // device would answer it, rather than as an empty list the client cannot tell
                // from "this family has no tools".
                reply = Reply::Error(crate::mcp::jsonrpc_error_body(
                    request_id.clone(),
                    -32602,
                    &message,
                ));
            }
        }
        if let (Some(allowed), true) = (filter, is_tools_list) {
            if let Reply::Result(result) = &mut reply {
                // `filter_tools_for` runs the global allow-list filter first and then removes any
                // tool bound to a foreign workspace; calling both would do the first pass twice.
                crate::mcp::filter_tools_for(result, allowed, &app.principal().workspace);
            }
        }
        // **THE ROW'S FIELDS THE ANSWER MINTED.** A `txn.begin` learns its id only from its own
        // answer, and a `commit`/`abort` answers the receipt; both are copied onto the row so the
        // page groups by the record instead of drawing an unknown, purpose-less begin.
        if let Some(answer_txn) = copy_transaction_answer(tool.as_deref(), &reply, &mut evidence) {
            row_txn = Some(answer_txn);
        }
        // The audit keeps the outcome as a code; the live event also carries the device's own
        // sentence, because the panel is where a person reads why a call was refused.
        let detail = if tool.as_deref() == Some("runs.exec") {
            run_detail(&reply)
        } else {
            reply_detail(&reply)
        };
        // **A TOOL THAT ANSWERED IS NOT NECESSARILY A SUCCESS.** MCP puts the failure in the
        // result (`isError: true` with its reason), and a run says so with its exit code. A
        // device older than that rule refuses a `tools/call` with a JSON-RPC error envelope.
        // All three become a non-200 audit line; the HTTP answer to the caller is untouched,
        // and a protocol error on ping/initialize/tools/list stays a 200 answer.
        let tool_failure = tool_failure(&reply, tool.as_deref());
        let (ok, status, audit_detail, live_detail) = match &reply {
            Reply::Result(_) => match tool_failure {
                Some(reason) => (false, TOOL_REFUSED_STATUS, Some(reason.clone()), reason),
                None => (
                    true,
                    StatusCode::OK,
                    detail.clone(),
                    detail.clone().unwrap_or_default(),
                ),
            },
            Reply::Error(_) => match tool_failure {
                Some(reason) => (false, TOOL_REFUSED_STATUS, Some(reason.clone()), reason),
                None => (
                    false,
                    StatusCode::OK,
                    detail.clone(),
                    error_message(&reply)
                        .map(bounded_detail)
                        .unwrap_or_else(|| detail.clone().unwrap_or_default()),
                ),
            },
        };
        // A session that closed successfully ends its transaction. New devices abort the
        // session-bound record themselves and say so in the first text JSON; old devices omit that
        // fact and retain the legacy post-close commit.
        if ok && tool.as_deref() == Some("terminal.close") {
            if let Some(session) = call_session.as_deref() {
                if terminal_close_reports_txn_cleanup(&reply) {
                    forget_session_txn(app, device_id, session).await;
                } else {
                    close_session_txn(app, device_id, session).await;
                }
            }
        }
        // The row's words match the form's for the one failure a person causes by typing a
        // command: "Could not run the command", with the device's reason one click away.
        let publish_sentence = if tool.as_deref() == Some("runs.exec") && !ok {
            "Could not run the command".to_owned()
        } else {
            publish_sentence
        };
        if tool.as_deref() == Some("runs.exec") {
            // The evidence object is the page's, not the audit's: a run with no arguments still
            // gets one so its exit facts have somewhere to live.
            if let Some(run) = run_evidence(&reply) {
                let evidence = evidence.get_or_insert_with(|| json!({}));
                if let Some(object) = evidence.as_object_mut() {
                    if let Some(output) = run.tail {
                        object.insert("output".to_owned(), json!(output));
                    }
                    if let Some(exit_code) = run.exit_code {
                        object.insert("exit_code".to_owned(), json!(exit_code));
                    }
                    if let Some(timed_out) = run.timed_out {
                        object.insert("timed_out".to_owned(), json!(timed_out));
                    }
                }
            }
        }
        // A screenshot is evidence a row can open, not a data URL in an event: the image stays
        // in the console's memory, and the event names the path and the moment. A device answer
        // that is not a PNG is still the device's result, but it gets no `shot` it cannot serve.
        if ok && tool.as_deref() == Some("screen.capture") {
            if let (Some(device), Some(encoded)) = (audit_id.as_deref(), screen_png(&reply)) {
                let captured_at_ms = (app.now)();
                if let Some(image_id) =
                    app.captures
                        .remember_for(device, &encoded, &app.principal().workspace)
                {
                    let evidence = evidence.get_or_insert_with(|| json!({}));
                    if let Some(object) = evidence.as_object_mut() {
                        object.insert(
                            "shot".to_owned(),
                            json!(format!("/activity/shot/{device}/{image_id}")),
                        );
                        object.insert("captured_at_ms".to_owned(), json!(captured_at_ms));
                    }
                }
            }
        }
        // **THE DEVICE'S VERDICT IS NOT THE TRANSPORT'S `ok`.** An `unknown` replay still answered,
        // so `ok` stays true while these additive fields say the result was not confirmed. Only a
        // `runs.exec` answer carries them; the web decides which of the two draws the row.
        let (error_kind, outcome) = if tool.as_deref() == Some("runs.exec") {
            match run_verdict(&reply) {
                Some((kind, phrase)) => ((kind != NO_ERROR_KIND).then_some(kind), Some(phrase)),
                None => (None, None),
            }
        } else {
            (None, None)
        };
        // A successful poll of a screen read is the console redrawing what it already has.
        // It is neither an audit line nor a live event; a failed poll still writes its `poll`
        // line below, so the operator can find the machine's silence in the Activity Table.
        let silent_poll = poll && ok && is_poll_read(tool.as_deref());
        if !silent_poll {
            app.publish_work(
                poll,
                LiveCall {
                    device_id: audit_id.as_deref(),
                    tool: tool.as_deref(),
                    sentence: &publish_sentence,
                    status,
                    ok,
                    detail: &live_detail,
                    ms: started.elapsed().as_millis() as u64,
                    evidence,
                    caller: identity.caller,
                    token_id: identity.token_id,
                    trace: Some(&trace),
                    txn: row_txn.as_deref(),
                    machine_seq,
                    error_kind,
                    outcome,
                },
            );
            app.record_facts(AuditFacts {
                kind: if poll { "poll" } else { "mcp" },
                device_id: audit_id.as_deref(),
                status,
                detail: audit_detail.as_deref(),
                tool: tool.as_deref(),
                token_id: identity.token_id,
                caller: Some(identity.caller),
                trace: Some(&trace),
                txn: row_txn.as_deref(),
                machine_seq,
            })
            .await;
        }
        Ok(reply)
    }
}

/// Forward one MCP exchange and turn the reply into the HTTP response.
///
/// A device `error` envelope is HTTP 200 with the JSON-RPC body unchanged: an MCP client treats a
/// non-2xx as a transport failure and would lose the error's code and message.
pub(super) async fn forward(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    identity: CallIdentity<'_>,
    request: Value,
    invalid_params_status: StatusCode,
    filter: Option<&[String]>,
) -> Response {
    match proxy_reply(
        app,
        device_id,
        auth,
        identity,
        request,
        invalid_params_status,
        filter,
    )
    .await
    {
        Ok(Reply::Result(result)) => (StatusCode::OK, Json(result)).into_response(),
        Ok(Reply::Error(error)) => (StatusCode::OK, Json(error)).into_response(),
        Err(response) => *response,
    }
}

/// `POST /mcp`: verify the operator's grant, enforce the tool it permits, then forward one MCP
/// exchange over the device channel.
///
/// The console verifies its own signature, which is what makes this route refuse a grant altered in
/// transit. It also enforces the grant's tools before the frame leaves: a `tools/call` naming a tool
/// the grant does not cover is a 403 JSON-RPC error, audited with the tool name and `denied`. The
/// verified grant itself travels with every frame, so the device can re-verify the same bytes offline
/// and apply its own authorization rules as well; the proxy's check is defence in depth, not the
/// only one.
///
/// A device `error` envelope is an MCP-level answer, not a transport failure: it is returned as HTTP
/// 200 with the JSON-RPC body unchanged, because an MCP client treats a non-2xx as a transport
/// failure and would lose the error's `code`/`message`/`data`.
///
/// A device that is between connections (the request waits [`crate::channels::RECONNECT_WAIT`] for
/// the next one) returns 503, because nothing was written and the operator's client can retry. The
/// sentence and the retry hint come from [`LinkState`]: "reconnecting" (with `retry_after_ms`) while
/// the last frame is recent, otherwise "not connected since <age>" with no hint. A request whose
/// channel closed after the frame was written returns 502 with no retry hint: the outcome is
/// unknown, and a retry could execute it twice. 504 remains the request the device took and did not
/// answer.
///
/// This route's refusals are audited: the operator session has already proved a credential. The
/// standard route (`/mcp/:id`) shares the same three pieces and sends its pre-authentication refusals
/// to the denial log instead.
pub(super) async fn proxy_mcp(
    State(app): State<AppState>,
    session: OperatorSession,
    headers: HeaderMap,
    Json(body): Json<McpProxy>,
) -> Response {
    if let Err(error) = workspace::require_operator(&app, &session.principal).await {
        return error.into_response();
    }
    let audit_id = audit_device_id(&body.device_id);

    if let Err(error) = ensure_registered(&app, &body.device_id) {
        return app
            .deny_from(Some(Caller::Console), audit_id.as_deref(), error)
            .await
            .into_response();
    }
    if let Err(error) = resolve_device(&app, &body.device_id) {
        return app
            .deny_from(Some(Caller::Console), audit_id.as_deref(), error)
            .await
            .into_response();
    }
    // C1: a portable principal credential is a whole authority of its own, forwarded unverified.
    // The console has no workspace pin, so it never treats the claims as authority here; the
    // device's one authorize pass is the decision. The page session still authenticates the HTTP
    // request, but the frame carries one authority: the credential, never a grant or token beside
    // it. With the flag off the header is not read at all and this is today's path exactly.
    let principal = if app.c1_assertions {
        match crate::mcp::principal_from_headers(&headers) {
            Ok(principal) => principal,
            Err(problem) => {
                return app
                    .deny_from(
                        Some(Caller::Console),
                        audit_id.as_deref(),
                        ApiError::bad_request(problem.code()),
                    )
                    .await
                    .into_response()
            }
        }
    } else {
        None
    };
    if principal.is_some() && (body.grant.is_some() || crate::mcp::bearer_value(&headers).is_some())
    {
        return app
            .deny_from(
                Some(Caller::Console),
                audit_id.as_deref(),
                ApiError::bad_request("multiple_authorities"),
            )
            .await
            .into_response();
    }
    // The operator's session is the credential. A legacy client may still present a grant, verified
    // exactly as before; a client that presents none gets the operator's own authority: every tool on
    // the named device, destructive allowed. "I have a token" means "I may do everything".
    let legacy = match &body.grant {
        Some(grant) => {
            if let Err(error) = verify_presented(&app, &body.device_id, grant) {
                return app
                    .deny_from(Some(Caller::Console), audit_id.as_deref(), error)
                    .await
                    .into_response();
            }
            Some(grant)
        }
        None => None,
    };
    let operator_scope = operator_scope(&body.device_id);
    // A grant on this route is a client still using the operator transport: it is not the console's
    // own page, so the console opens no transaction for it. The page never presents one.
    let auto_txn = body.grant.is_none();
    let auth = match (&legacy, &principal) {
        (_, Some(credential)) => RequestAuth::Principal(credential),
        (Some(grant), None) => RequestAuth::Grant(grant),
        (None, None) => RequestAuth::Token(&operator_scope),
    };
    forward(
        &app,
        &body.device_id,
        &auth,
        CallIdentity {
            caller: Caller::Console,
            token_id: None,
            // The page's own automatic reads say so. A legacy grant on this route is a client that
            // still uses the operator transport; it must not be able to hide behind the marker.
            poll: body.poll && body.grant.is_none(),
            auto_txn,
        },
        body.request,
        StatusCode::BAD_REQUEST,
        None,
    )
    .await
}
