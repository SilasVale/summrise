//! The dispatch core of the entry door's stream half: the handler types, the installed arms
//! and the one build that shares a stream in-flight budget across them.
//!
//! C4 of C5b M3b removed the unary entry arms (`auth.exchange`, `auth.refresh`, `route.grant`)
//! with the console's bootstrap and route-grant modules: they now belong to the control role and
//! the device entry. What remains at the console is the stream carrier the device's entry door
//! opens on its channel: `stream.request` and the upstream receive arm. The stream's own reading
//! stays in [`super::stream`].

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::Router;
use summrise_protocol::{EntryCall, EntryReply, EntryStreamFrame, EntryStreamUp};

use crate::http::AppState;
use crate::workspace::PrincipalId;

use super::stream::stream_request;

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

    /// The hub target the registration named (tests read it back).
    #[cfg(test)]
    pub(crate) fn target(&self) -> &str {
        &self.0
    }
}

/// The identity an entry handler verified, inserted into the request it runs.
///
/// It is insertable only by this module - a header, cookie or route can never produce it - and it
/// is the one operator identity [`crate::http`] believes: the console keeps no browser session to
/// rank before it. The fields stay crate-private; `testing::entry_principal` is the test seam.
#[derive(Clone, Debug)]
pub struct EntryPrincipal {
    /// The member it claimed to be.
    pub(crate) principal: PrincipalId,
}

/// The two dispatches one installed entry door runs: the stream arm and the upstream receive arm.
/// One build shares one stream in-flight budget across the arms it makes.
pub(crate) struct EntryHandlers {
    pub(crate) stream: EntryStreamHandler,
    pub(crate) stream_up: EntryStreamUpHandler,
}

/// Build every entry dispatch over one router and app.
///
/// The stream in-flight budget is one `Semaphore` per build: the cap is per installed door
/// (ruling ④), not a process global, so two doors in one test process do not starve each other.
pub(crate) fn build_handlers(router: Router, app: AppState, enabled: bool) -> EntryHandlers {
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
    // The Ops frame hub retired with the Ops workspace (S5 P2): no registered feed remains for
    // the entry stream to ask for a keyframe, so the upstream arm forwards nothing.
    let stream_up: EntryStreamUpHandler = Arc::new(|key, up| {
        let forward = |_feed: &FeedKey| false;
        crate::entry::stream_up_receive(key, up, &forward);
    });
    EntryHandlers { stream, stream_up }
}

/// Install every entry dispatch on a channel registry: the one production wiring point.
///
/// The stream and upstream arms are built together so they share one stream in-flight budget;
/// installing them separately would hand out two caps for one door.
pub(crate) fn install(
    channels: &crate::channels::ChannelRegistry,
    router: Router,
    app: AppState,
    enabled: bool,
) {
    let built = build_handlers(router, app, enabled);
    channels.install_entry_stream(built.stream, built.stream_up);
}
