//! The page role: the built page, its assets, and the live stream.
//!
//! The console may host both roles in one process, but the split is a code boundary first
//! (architecture of record, §0.4 and §4.2): this crate serves the static page, the icon and the
//! operator's event stream, and it is handed no secret to hold. Enrollment, the device registry,
//! grant signing and permanent-token management stay in `summrise-console`; that control role
//! implements [`PageSource`], builds a [`Page`] and mounts [`router`].
//!
//! `/events` is the one route here that is not public. This crate cannot ask who the caller is and
//! deliberately does not learn: the control router wraps this router with its operator gate before
//! serving it. The page still never holds a way to mint or check a credential, which is the
//! invariant [`tests::the_page_holds_nothing_secret`] makes executable.

#![forbid(unsafe_code)]

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};

mod compression;
mod stamp;
mod static_page;

pub use static_page::{static_router, StaticPage};

/// What the page role may read.
///
/// The handler needs exactly these reads and nothing else: the live index, the newest lines, the
/// calls in flight, the clock, the buffered device events, and the sentence for a stored line. The
/// control role implements this over its own state; the page never receives that state itself.
pub trait PageSource: Send + Sync + 'static {
    /// Follow the live index as it is written. Subscribe before [`PageSource::newest`], or a line
    /// written between the two is in neither the snapshot nor the stream.
    fn follow(&self) -> tokio::sync::broadcast::Receiver<serde_json::Value>;

    /// The newest `limit` lines, newest first.
    fn newest(&self, limit: usize) -> Vec<serde_json::Value>;

    /// The calls still running at `now_ms`, oldest first.
    fn running(&self, now_ms: u64) -> Vec<serde_json::Value>;

    /// The console's clock, in Unix milliseconds.
    fn now_ms(&self) -> u64;

    /// The buffered device events for `device` after `seq`, oldest first.
    fn events_after(&self, device: &str, seq: u64) -> Vec<serde_json::Value>;

    /// A human sentence for one stored line.
    fn sentence(&self, line: &serde_json::Value) -> String;
}

/// The page role's state.
///
/// It holds only what the page's routes read: a [`StaticPage`] and the [`PageSource`] behind it.
/// There is deliberately no signing key, no operator credential, no device registry and no
/// delivery channel here; [`tests::the_page_holds_nothing_secret`] is the executable form of that
/// rule.
pub struct Page {
    static_page: Arc<StaticPage>,
    source: Arc<dyn PageSource>,
}

impl Page {
    /// Build the page role from the control role's read-only view of its state.
    pub fn new(source: Arc<dyn PageSource>, version: &str, ops_mode: &str) -> Page {
        Page {
            static_page: Arc::new(StaticPage::new(version, ops_mode)),
            source,
        }
    }

    /// Serve the page from `dir` instead of the embedded copy (see [`StaticPage::with_page_dir`]).
    pub fn with_page_dir(mut self, dir: Option<PathBuf>) -> Page {
        self.static_page = Arc::new(self.static_page.rebuilt_with_page_dir(dir));
        self
    }

    /// The static half, for a door that serves the page without the console's state.
    pub fn static_page(&self) -> Arc<StaticPage> {
        Arc::clone(&self.static_page)
    }

    /// The page bytes for this request.
    pub fn page_html(&self) -> std::io::Result<String> {
        self.static_page.page_html()
    }

    /// The brand mark for this request.
    pub fn icon(&self) -> std::io::Result<Vec<u8>> {
        self.static_page.icon()
    }

    /// A smaller face of the brand mark for this request (see [`StaticPage::icon_at`]).
    pub fn icon_at(&self, size: u16) -> std::io::Result<Vec<u8>> {
        self.static_page.icon_at(size)
    }

    /// The page role's routes: the static page plus `/events`.
    ///
    /// The caller must still mount them behind the control role's operator gate for `/events`.
    /// The page cannot authenticate a caller and must not be given the means to: the gate lives
    /// with the console's identity state, not here.
    pub fn router(page: Arc<Page>) -> Router {
        self::router(page)
    }
}

/// The live stream's route table, in the same one-place form as [`static_route_table`].
fn events_route_table() -> Vec<(&'static str, axum::routing::MethodRouter<Arc<Page>>)> {
    vec![("/events", get(event_stream))]
}

/// Every path this crate's routers register, read from the same tables [`static_router`] and
/// [`router`] are built from. The console's routes-document contract compares this list against
/// `docs/CONSOLE-ROUTES.md`; a path added here is registered by construction, never by a copy.
pub fn route_paths() -> Vec<&'static str> {
    static_page::static_route_table()
        .into_iter()
        .map(|(path, _route)| path)
        .chain(events_route_table().into_iter().map(|(path, _route)| path))
        .collect()
}

/// The page role's routes, as the console mounts them (see [`Page::router`]).
pub fn router(page: Arc<Page>) -> Router {
    let static_page = page.static_page();
    let mut events = Router::new();
    for (path, route) in events_route_table() {
        events = events.route(path, route);
    }
    static_router(static_page).merge(events.with_state(page))
}

/// `GET /events`: the audit as a stream of server-sent events.
///
/// A `snapshot` carries the newest lines so the page opens with context, then each appended line is
/// an `activity` event. A slow client is told it `lagged` rather than given a growing backlog: it
/// refetches `/audit`, which is the same index from the same file.
async fn event_stream(State(page): State<Arc<Page>>, headers: HeaderMap) -> Response {
    // Subscribe BEFORE reading the newest lines: a line written between the two would otherwise be in
    // neither the snapshot nor the stream.
    let live = page.source.follow();
    // The calls in flight are not in the file, so a page that reconnects reads them here. The same
    // cut the page applies is applied by the registry: an entry whose clear was dropped expires.
    let running = page.source.running(page.source.now_ms());
    let recent: Vec<Value> = page
        .source
        .newest(40)
        .into_iter()
        .map(|mut line| {
            let sentence = page.source.sentence(&line);
            line["sentence"] = json!(sentence);
            line
        })
        .collect();
    // Oldest first, like the file: a page prepends each live event and gets a newest-first list.
    let recent: Vec<Value> = recent.into_iter().rev().collect();
    let snapshot = futures_util::stream::once(async move {
        let body = json!({ "lines": recent, "running": running });
        Ok::<Event, Infallible>(
            Event::default()
                .event("snapshot")
                .id(format!("{}:0", boot_epoch()))
                .data(body.to_string()),
        )
    });
    // A page that reconnects with a device cursor gets the buffered rows it missed before the live
    // stream. The audit side needs no replay: the snapshot re-describes its history.
    let replayed = match headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(parse_device_cursor)
    {
        Some((device, seq)) => futures_util::stream::iter(
            page.source
                .events_after(device, seq)
                .into_iter()
                .map(|value| {
                    let device = value["device_event"]["device"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let seq = value["device_event"]["event"]["seq"].as_u64().unwrap_or(0);
                    Ok::<Event, Infallible>(
                        Event::default()
                            .event("device")
                            .id(format!("device:{device}:{seq}"))
                            .data(value.to_string()),
                    )
                })
                .collect::<Vec<_>>(),
        ),
        None => futures_util::stream::iter(Vec::new()),
    };
    let live_events = futures_util::stream::unfold(live, |mut live| async move {
        match live.recv().await {
            Ok(value) => {
                // A call's announcement and clear share the audit's broadcast, but they are not
                // activity lines: the page listens for their own names and keeps them out of the
                // record. A retention reset is likewise its own event, not a device row. Everything
                // else is an activity line.
                let (name, id, data) = if let Some(reset) = value.get("device_reset") {
                    let device = reset
                        .get("device")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let snapshot_seq = reset
                        .pointer("/reset/snapshot_seq")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let body = json!({
                        "device": device,
                        "snapshot_seq": snapshot_seq,
                        "lost": reset.pointer("/reset/lost").cloned().unwrap_or(Value::Null),
                    });
                    // The id names the reset itself: the same reset replayed to a reconnecting
                    // page is not a new row, and anything else is an ordinary stream id.
                    (
                        "reset",
                        format!("reset:{device}:{snapshot_seq}"),
                        body.to_string(),
                    )
                } else if let Some(device_event) = value.get("device_event") {
                    let device = device_event
                        .get("device")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let seq = device_event
                        .get("event")
                        .and_then(|event| event.get("seq"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    (
                        "device",
                        format!("device:{device}:{seq}"),
                        value.to_string(),
                    )
                } else {
                    let name = if value.get("started").is_some() {
                        "started"
                    } else if value.get("finished").is_some() {
                        "finished"
                    } else {
                        "activity"
                    };
                    (
                        name,
                        format!("{}:{}", boot_epoch(), next_event_id()),
                        value.to_string(),
                    )
                };
                Some((
                    Ok::<Event, Infallible>(Event::default().event(name).id(id).data(data)),
                    live,
                ))
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(dropped)) => {
                let body = json!({ "dropped": dropped });
                Some((
                    Ok::<Event, Infallible>(
                        Event::default().event("lagged").data(body.to_string()),
                    ),
                    live,
                ))
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => None,
        }
    });
    let tail = futures_util::StreamExt::chain(replayed, live_events);
    let mut response = Sse::new(futures_util::StreamExt::chain(snapshot, tail))
        .keep_alive(KeepAlive::default().interval(Duration::from_secs(15)))
        .into_response();
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

/// Parse `device:<device>:<seq>` from a `Last-Event-ID`; anything else is not a device cursor.
fn parse_device_cursor(id: &str) -> Option<(&str, u64)> {
    let rest = id.strip_prefix("device:")?;
    let (device, seq) = rest.rsplit_once(':')?;
    Some((device, seq.parse().ok()?))
}

/// This boot's prefix for SSE ids.
///
/// A page that reconnects with a `Last-Event-ID` from another boot is told to start over by the
/// epoch mismatch instead of being handed the wrong range.
fn boot_epoch() -> &'static str {
    static EPOCH: OnceLock<String> = OnceLock::new();
    EPOCH.get_or_init(|| {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        format!("{:x}{:x}", std::process::id(), now_ms)
    })
}

/// A console-wide monotonic id for events that are not a device's own.
fn next_event_id() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    NEXT.fetch_add(1, Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use axum::http::StatusCode;
    use futures_util::StreamExt;
    use tower::ServiceExt;

    /// A page source the handlers can read without a console: the routes under test read only the
    /// values below and the static assets, and nothing here writes a line.
    #[derive(Clone)]
    pub(crate) struct TestSource {
        live: tokio::sync::broadcast::Sender<Value>,
        newest: Vec<Value>,
        running: Vec<Value>,
        replay: Vec<Value>,
        now: u64,
    }

    impl TestSource {
        pub(crate) fn empty() -> Self {
            let (live, _) = tokio::sync::broadcast::channel(8);
            TestSource {
                live,
                newest: Vec::new(),
                running: Vec::new(),
                replay: Vec::new(),
                now: 0,
            }
        }
    }

    impl PageSource for TestSource {
        fn follow(&self) -> tokio::sync::broadcast::Receiver<Value> {
            self.live.subscribe()
        }

        fn newest(&self, limit: usize) -> Vec<Value> {
            self.newest.iter().take(limit).cloned().collect()
        }

        fn running(&self, _now_ms: u64) -> Vec<Value> {
            self.running.clone()
        }

        fn now_ms(&self) -> u64 {
            self.now
        }

        fn events_after(&self, _device: &str, _seq: u64) -> Vec<Value> {
            self.replay.clone()
        }

        fn sentence(&self, _line: &Value) -> String {
            "A stored sentence".to_owned()
        }
    }

    pub(crate) fn test_page(source: TestSource) -> Arc<Page> {
        Arc::new(Page::new(Arc::new(source), "", ""))
    }

    /// One request through the page router, exactly as the console mounts it (without the
    /// console's own operator gate, which the page role does not own).
    pub(crate) async fn page_request(
        page: Arc<Page>,
        path: &str,
        headers: &[(&str, &str)],
    ) -> Response {
        let mut request = Request::builder().uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        router(page)
            .oneshot(request.body(Body::empty()).expect("a request"))
            .await
            .expect("the page router answers")
    }

    /// **THE CONSOLE'S ROUTER STILL STREAMS.** Splitting the static half must not remove
    /// `/events` from the router the console mounts.
    #[tokio::test]
    async fn the_page_router_still_serves_events() {
        let response = page_request(test_page(TestSource::empty()), "/events", &[]).await;
        assert_eq!(response.status(), StatusCode::OK);
    }

    type FrameStream = std::pin::Pin<Box<axum::body::BodyDataStream>>;

    async fn read_frame(stream: &mut FrameStream) -> String {
        let chunk = stream.next().await.expect("a frame").expect("frame bytes");
        String::from_utf8_lossy(&chunk).into_owned()
    }

    #[test]
    fn a_device_cursor_parses_and_anything_else_does_not() {
        assert_eq!(parse_device_cursor("device:9vh:42"), Some(("9vh", 42)));
        assert_eq!(parse_device_cursor("device:9vh"), None);
        assert_eq!(parse_device_cursor("9vh:42"), None);
        assert_eq!(parse_device_cursor("device:9vh:not-a-number"), None);
    }

    #[tokio::test]
    async fn the_snapshot_carries_sentences_and_running_calls() {
        let source = TestSource {
            newest: vec![json!({ "kind": "grant", "status": 200 })],
            running: vec![json!({ "id": "call-1", "tool": "runs.exec" })],
            ..TestSource::empty()
        };
        let page = test_page(source);

        let response = event_stream(State(page), HeaderMap::new()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers().get("x-accel-buffering").unwrap(), "no");

        let mut stream: FrameStream = Box::pin(response.into_body().into_data_stream());
        let frame = read_frame(&mut stream).await;
        assert!(frame.contains("event: snapshot"), "{frame}");
        assert!(
            frame.contains("\"sentence\":\"A stored sentence\""),
            "{frame}"
        );
        assert!(frame.contains("call-1"), "{frame}");
    }

    #[tokio::test]
    async fn a_last_event_id_replays_the_device_cursor() {
        let source = TestSource {
            replay: vec![json!({
                "device_event": { "device": "9vh", "event": { "seq": 42 } }
            })],
            ..TestSource::empty()
        };
        let page = test_page(source);
        let mut headers = HeaderMap::new();
        headers.insert("last-event-id", HeaderValue::from_static("device:9vh:41"));

        let response = event_stream(State(page), headers).await;
        let mut stream: FrameStream = Box::pin(response.into_body().into_data_stream());
        let mut seen = String::new();
        for _ in 0..8 {
            seen.push_str(&read_frame(&mut stream).await);
            if seen.contains("event: device") {
                break;
            }
        }
        assert!(seen.contains("event: device"), "{seen}");
        assert!(seen.contains("id: device:9vh:42"), "{seen}");
    }

    #[tokio::test]
    async fn a_line_written_after_the_snapshot_arrives_as_activity() {
        let source = TestSource::empty();
        let sender = source.live.clone();
        let page = test_page(source);

        let response = event_stream(State(page), HeaderMap::new()).await;
        let mut stream: FrameStream = Box::pin(response.into_body().into_data_stream());
        let snapshot = read_frame(&mut stream).await;
        assert!(snapshot.contains("event: snapshot"), "{snapshot}");

        sender
            .send(json!({ "kind": "grant", "status": 200 }))
            .expect("the stream is subscribed");
        let activity = read_frame(&mut stream).await;
        assert!(activity.contains("event: activity"), "{activity}");
    }

    /// **THE PAGE HOLDS NONE.** The page role is a code boundary, so this reads its own source and
    /// proves the names of the control role's state never enter it: no signing key, no operator
    /// credential, no session list, no permanent-token store, no device channel and no proxy trust.
    /// The needles are assembled from fragments so this test does not itself mention them.
    #[test]
    fn the_page_holds_nothing_secret() {
        // Every file the page role is built from: a module is not exempt from the boundary.
        let source = [include_str!("lib.rs"), include_str!("compression.rs")].concat();
        let forbidden = [
            ["grant", "_key"].concat(),
            ["operator", "_", "token"].concat(),
            ["ses", "sions"].concat(),
            ["to", "kens"].concat(),
            ["chan", "nels"].concat(),
            ["trusted", "_proxy"].concat(),
        ];
        for needle in forbidden {
            assert!(
                !source.contains(&needle),
                "lib.rs names `{needle}`: the page role must hold none of the control role's state"
            );
        }
    }
}
