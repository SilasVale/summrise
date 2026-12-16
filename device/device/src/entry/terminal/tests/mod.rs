//! The terminal stream tests, grouped by the surface they exercise; the shared fixtures live here.

mod feed;
mod handler;
mod opener;
mod refusal;
mod relay;
mod request;
mod sse;

use std::collections::VecDeque;
use std::future::pending;

use axum::body::to_bytes;
use axum::extract::ConnectInfo;
use axum::http::Request;
use futures_util::StreamExt as _;
use tower::ServiceExt as _;

use super::*;
use crate::entry::door::StreamRegistry;
use crate::entry::stream::{Feed, StreamSource, ViewerCaps};
use crate::entry::test_support;

fn limits() -> RelayLimits {
    RelayLimits {
        max_frame: 1024,
        feed_budget: 4096,
        viewer_slots: 2,
        viewers_per_feed: 2,
        idle: Duration::from_secs(60),
    }
}

/// The peer extension the served door's hygiene layer reads; a router driven without a
/// listener must add it, exactly as a real connection would.
fn with_peer(mut request: Request<Body>) -> Request<Body> {
    request
        .extensions_mut()
        .insert(ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            1234,
        ))));
    request
}

/// An upstream scripted by the test: chunks, then a clean end or one failure.
struct Scripted {
    chunks: VecDeque<Result<Arc<[u8]>, ()>>,
    end: Option<StreamEnd>,
}

impl Scripted {
    fn chunks(chunks: impl IntoIterator<Item = &'static [u8]>) -> Scripted {
        Scripted {
            chunks: chunks
                .into_iter()
                .map(|chunk| Ok(Arc::from(chunk)))
                .collect(),
            end: Some(StreamEnd::UpstreamEnd),
        }
    }

    fn fails() -> Scripted {
        Scripted {
            chunks: VecDeque::new(),
            end: Some(StreamEnd::UpstreamError),
        }
    }
}

impl StreamSource for Scripted {
    async fn next_chunk(&mut self) -> Option<Result<Arc<[u8]>, ()>> {
        if let Some(chunk) = self.chunks.pop_front() {
            return Some(chunk);
        }
        match self.end.take() {
            Some(StreamEnd::UpstreamEnd) => None,
            Some(_) => Some(Err(())),
            None => None,
        }
    }
}

/// A source that never produces: the disconnect and idle tests end the relay, not the source.
struct Silent;

impl StreamSource for Silent {
    async fn next_chunk(&mut self) -> Option<Result<Arc<[u8]>, ()>> {
        pending().await
    }
}

/// The SSE body of one viewer, read whole (the feed must end for this to return).
async fn body_text(viewer: Viewer) -> String {
    let bytes = to_bytes(sse_response(viewer).into_body(), usize::MAX)
        .await
        .expect("the SSE body reads");
    String::from_utf8(bytes.to_vec()).expect("SSE is UTF-8")
}

fn terminal_key(device: &str, session: &str) -> FeedKey {
    FeedKey::Terminal {
        device: device.to_owned(),
        session: session.to_owned(),
    }
}

/// One `GET /terminal/<device>/<session>/stream` through the real router with a cookie:
/// (status, Retry-After, body).
async fn ask_terminal(
    door: &test_support::AuthDoor,
    cookie: &str,
    path: &str,
) -> (StatusCode, Option<String>, Value) {
    let request = Request::builder()
        .uri(path)
        .header("host", "localhost")
        .header("cookie", cookie)
        .body(Body::empty())
        .expect("a request");
    let answer = door
        .router()
        .oneshot(with_peer(request))
        .await
        .expect("the router");
    let status = answer.status();
    let retry_after = answer
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let body = to_bytes(answer.into_body(), usize::MAX)
        .await
        .expect("the body");
    let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, retry_after, body)
}
