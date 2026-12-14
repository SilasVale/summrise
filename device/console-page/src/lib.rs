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

mod compression;

mod events;
/// The signed page-directory manifest chain (C2/B5): root → epoch subkey →
/// manifest → per-file SHA-256, verified before a directory page is served.
pub mod manifest;
mod stamp;
mod static_page;

pub use events::{route_paths, router, Page};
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::Request;
    use axum::response::Response;
    use serde_json::Value;
    use tower::ServiceExt;

    /// A page source the handlers can read without a console: the routes under test read only the
    /// values below and the static assets, and nothing here writes a line.
    #[derive(Clone)]
    pub(crate) struct TestSource {
        pub(crate) live: tokio::sync::broadcast::Sender<Value>,
        pub(crate) newest: Vec<Value>,
        pub(crate) running: Vec<Value>,
        pub(crate) replay: Vec<Value>,
        pub(crate) now: u64,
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

    /// **THE PAGE HOLDS NONE.** The page role is a code boundary, so this reads its own source and
    /// proves the names of the control role's state never enter it: no signing key, no operator
    /// credential, no session list, no permanent-token store, no device channel and no proxy trust.
    /// The needles are assembled from fragments so this test does not itself mention them.
    #[test]
    fn the_page_holds_nothing_secret() {
        // Every file the page role is built from: a module is not exempt from the boundary.
        let source = [
            include_str!("lib.rs"),
            include_str!("compression.rs"),
            include_str!("events.rs"),
            include_str!("stamp.rs"),
            include_str!("static_page.rs"),
        ]
        .concat();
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
