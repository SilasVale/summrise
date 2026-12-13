//! The dispatch core of the entry door: the handler types, the three installed arms
//! and the one `handle` that answers a unary entry call.
//!
//! `build_handlers` wires the unary, stream and upstream arms over one router and
//! app (one shared stream in-flight budget per build); `install` is the production
//! wiring point onto a channel registry. The bootstrap operations (`auth.exchange`,
//! `auth.refresh`, `route.grant`) and the credential verification stay in [`super`];
//! the stream carrying half stays in [`super::stream`].

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::Router;
use serde_json::Value;
use summrise_protocol::{
    EntryCall, EntryCallError, EntryReply, EntryStreamFrame, EntryStreamUp, ENTRY_OP_EXCHANGE,
    ENTRY_OP_HTTP_REQUEST, ENTRY_OP_REFRESH, ENTRY_OP_ROUTE_GRANT,
};

use crate::http::AppState;
use crate::workspace::{PrincipalId, Role as ConsoleRole};

use super::http_dispatch::{audit_http_dispatch, http_request};
use super::stream::stream_request;
use super::{exchange, refresh, route_grant};

/// The future one entry call answers with.
pub(crate) type EntryFuture = Pin<Box<dyn Future<Output = EntryReply> + Send>>;

/// The dispatch the device channel calls: the channel's authenticated device id, one entry
/// call in, one bounded reply out. The caller id is a channel fact (the mesh-authenticated
/// peer that opened the socket), never anything the frame body claims: it is the only source
/// a signed route may name as its caller.
pub(crate) type EntryHandler = Arc<dyn Fn(String, EntryCall) -> EntryFuture + Send + Sync>;

/// The future one stream call answers with: `None` once the stream opened (its frames ride the
/// sink), or the one unary refusal taken before it opened.
pub(crate) type EntryStreamFuture = Pin<Box<dyn Future<Output = Option<EntryReply>> + Send>>;

/// Where one opened stream's frames go, one at a time, in order. `true` means the frame was
/// taken; `false` means the sink is dead (the pump's receiver dropped or the socket closed) and
/// the stream must stop and drop its inner body at once - no terminal retry, no drain (ruling
/// I1, L519).
pub(crate) type EntryStreamSink =
    Arc<dyn Fn(EntryStreamFrame) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;

/// The stream dispatch: the channel's authenticated device id, one `stream.request` call and
/// the sink its frames ride, in; the pre-open refusal when there is one, out.
pub(crate) type EntryStreamHandler =
    Arc<dyn Fn(String, EntryCall, EntryStreamSink) -> EntryStreamFuture + Send + Sync>;

/// The upstream receive arm's installed shape: the stream's registered feed key when the id
/// named a registered stream, and the decoded upstream frame.
pub(crate) type EntryStreamUpHandler = Arc<dyn Fn(Option<&FeedKey>, &EntryStreamUp) + Send + Sync>;

/// Open streams the console side admits at once: the stream half of the device entry
/// `MAX_IN_FLIGHT=16` cap (ruling ④, shared value; the device crate's `MAX_IN_FLIGHT` in
/// `device/device/src/console_entry.rs` is the truth source on that side, and the protocol
/// crate defines no numeric copy - this mirror is the console-side enforcement of the same cap).
pub(crate) const MAX_ENTRY_STREAM_IN_FLIGHT: usize = 16;

/// One registered stream's feed identity: the hub target a `stream.request` named (its
/// `?target=` query), carried as an owned key so the receive arm can ask that target's feed
/// once. The `stream_id -> FeedKey` registration itself is the channel layer's local table
/// (built by the N3 same-shape registry; this slice only registers the passthrough key).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FeedKey(String);

impl FeedKey {
    pub(crate) fn new(target: &str) -> Self {
        Self(target.to_owned())
    }

    pub(crate) fn target(&self) -> &str {
        &self.0
    }
}

/// The identity an entry handler verified, inserted into the request it runs.
///
/// It is insertable only by this module - a header can never produce it - and it ranks below
/// Access and above an ordinary session in [`crate::http`]'s identity read.
#[derive(Clone, Debug)]
pub(crate) struct EntryPrincipal {
    /// The email the assertion named, when it named one.
    pub(crate) email: Option<String>,
    /// The workspace role the assertion claimed.
    pub(crate) role: ConsoleRole,
    /// The member it claimed to be.
    pub(crate) principal: PrincipalId,
}

/// The one dispatch for entry frames, capturing the router it runs handlers through.
///
/// The route-grant flag is read here, once, at install: production answers exactly
/// [`crate::router::route_grant_on`]'s process read, and the tests inject the pure value
/// through [`handler_with_route_flag`] instead of mutating the process environment.
// The test seam only: production installs all three arms together through [`install`], so the
// lib target has no caller and would otherwise warn.
#[cfg(test)]
pub(crate) fn handler(router: Router, app: AppState, enabled: bool) -> EntryHandler {
    build_handlers(router, app, enabled, crate::router::route_grant_on()).unary
}

/// [`handler`] with the route-grant flag value supplied: the flag-gate seam the entry tests
/// pin, so no test mutates the process env to reach the signed-route arm.
pub(crate) fn handler_with_route_flag(
    router: Router,
    app: AppState,
    enabled: bool,
    route_on: bool,
) -> EntryHandler {
    Arc::new(move |caller, call| {
        let router = router.clone();
        let app = Arc::clone(&app);
        Box::pin(async move { handle(router, app, enabled, route_on, caller, call).await })
    })
}

/// The three dispatches one installed entry door runs: the unary arm, the stream arm, and the
/// upstream receive arm. One build shares one stream in-flight budget across the arms it makes.
pub(crate) struct EntryHandlers {
    pub(crate) unary: EntryHandler,
    pub(crate) stream: EntryStreamHandler,
    pub(crate) stream_up: EntryStreamUpHandler,
}

/// Build every entry dispatch over one router and app, with the route-grant flag supplied.
///
/// The stream in-flight budget is one `Semaphore` per build: the cap is per installed door
/// (ruling ④), not a process global, so two doors in one test process do not starve each other.
pub(crate) fn build_handlers(
    router: Router,
    app: AppState,
    enabled: bool,
    route_on: bool,
) -> EntryHandlers {
    let unary = handler_with_route_flag(router.clone(), Arc::clone(&app), enabled, route_on);
    let in_flight = Arc::new(tokio::sync::Semaphore::new(MAX_ENTRY_STREAM_IN_FLIGHT));
    let stream = {
        let router = router.clone();
        let app = Arc::clone(&app);
        let in_flight = Arc::clone(&in_flight);
        Arc::new(move |caller, call, sink| {
            let router = router.clone();
            let app = Arc::clone(&app);
            let in_flight = Arc::clone(&in_flight);
            Box::pin(stream_request(
                router, app, enabled, caller, call, sink, in_flight,
            )) as EntryStreamFuture
        })
    };
    let stream_up = app.entry_stream_up_handler();
    EntryHandlers {
        unary,
        stream,
        stream_up,
    }
}

/// Install every entry dispatch on a channel registry: the one production wiring point.
///
/// The unary, stream and upstream arms are built together so they share one stream in-flight
/// budget; installing them separately would hand out two caps for one door.
pub(crate) fn install(
    channels: &crate::channels::ChannelRegistry,
    router: Router,
    app: AppState,
    enabled: bool,
) {
    let built = build_handlers(router, app, enabled, crate::router::route_grant_on());
    channels.set_entry(built.unary);
    channels.install_entry_stream(built.stream, built.stream_up);
}

/// Answer one entry call, or refuse it before any operation reads the body.
async fn handle(
    router: Router,
    app: AppState,
    enabled: bool,
    route_on: bool,
    caller: String,
    call: EntryCall,
) -> EntryReply {
    if !enabled {
        return EntryReply::refused("entry_not_enabled");
    }
    // Step 0 for the route arm: both flags gate before the body is read at all - a flag-off
    // route ask is refused without parsing or signing anything.
    if call.op == ENTRY_OP_ROUTE_GRANT && !route_on {
        return EntryReply::refused("entry_not_enabled");
    }
    if let Err(error) = call.validate() {
        let code = match error {
            EntryCallError::UnsupportedVersion => "unsupported_version",
            EntryCallError::UnknownOp => "unknown_op",
            EntryCallError::Malformed => "malformed",
        };
        // An http call refused here never reaches its arm, but it is still a dispatch
        // refusal (ruling Q3): it writes its one `entry_route` row, with no verified
        // actor - the body that failed validation names no trusted principal.
        if call.op == ENTRY_OP_HTTP_REQUEST {
            let claimed = |name: &str, hex_len: usize| {
                let text = call
                    .body
                    .get(name)
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if text.len() == hex_len {
                    text.to_owned()
                } else {
                    String::new()
                }
            };
            let entry_device = claimed("entry_device", 64);
            let request_id = claimed("request_id", 32);
            audit_http_dispatch(&app, &entry_device, &request_id, 0, Some(code), None).await;
        }
        return EntryReply::refused(code);
    }
    match call.op.as_str() {
        ENTRY_OP_EXCHANGE => exchange(&router, &app, &call.body).await,
        ENTRY_OP_REFRESH => refresh(&router, &app, &call.body).await,
        ENTRY_OP_HTTP_REQUEST => http_request(&router, &app, &call.body).await,
        ENTRY_OP_ROUTE_GRANT => route_grant(&app, &caller, &call.body).await,
        // `validate` closed the set; this arm is the compiler's exhaustive answer, not a policy.
        _ => EntryReply::refused("unknown_op"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use summrise_protocol::{EntryCall, EntryReply, ENTRY_OP_EXCHANGE};

    use super::super::tests::{caller_id, console, exchange_body, holder};
    use super::handler;

    #[tokio::test]
    async fn an_entry_call_is_refused_when_the_listener_is_off() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), false);
        let reply = handler(
            caller_id(),
            EntryCall::new(ENTRY_OP_EXCHANGE, exchange_body(&holder(), "x")),
        )
        .await;
        assert_eq!(reply, EntryReply::refused("entry_not_enabled"));
    }

    #[tokio::test]
    async fn an_unknown_entry_op_is_refused_before_its_body_is_read() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let mut call = EntryCall::new(ENTRY_OP_EXCHANGE, json!({}));
        call.op = "auth.logout".to_owned();
        assert_eq!(
            handler(caller_id(), call).await,
            EntryReply::refused("unknown_op")
        );
    }
}
