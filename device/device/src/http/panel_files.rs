//! The panel files API: listing, preview and diff over the one workspace root.
//!
//! Three doors on the same gate and sandbox: [`listing`] answers `GET /api/panel/files`,
//! [`preview`] answers `GET /api/panel/files/preview`, and [`diff`] answers
//! `GET /api/panel/files/diff` against a session baseline. The router in [`crate::http`]
//! mounts them; the shared query decoder lives in `listing`.

mod diff;
mod listing;
mod preview;

pub(crate) use diff::panel_files_diff_api;
pub(crate) use listing::{panel_files_api, panel_files_decode};
pub(crate) use preview::panel_files_preview_api;

#[cfg(test)]
mod test_support {
    use std::fs;
    use std::net::SocketAddr;
    use std::path::{Path, PathBuf};

    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::{Request, StatusCode};
    use axum::Router;
    use serde_json::Value;

    use crate::http::tests::{fixture, get, panel_meta, send, send_raw, Fixture};
    use crate::http::PANEL_TOKEN_HEADER;

    pub(crate) struct FilesApiFixture {
        pub(crate) app: Router,
        pub(crate) token: String,
        pub(crate) root: PathBuf,
        pub(crate) _fixture: Fixture,
    }

    impl FilesApiFixture {
        pub(crate) async fn new(label: &str) -> Self {
            let fixture = fixture(label, None);
            fixture.store.save(&fixture.store.initial()).unwrap();
            let root = fixture.config.files_root.clone();
            fs::write(root.join("bravo.txt"), b"second").expect("the second file fixture");
            fs::write(root.join("alpha.txt"), b"first").expect("the first file fixture");
            fs::create_dir(root.join("sub")).expect("the subdirectory fixture");
            fs::write(root.join("sub").join("inner.txt"), b"inner")
                .expect("the nested file fixture");
            let app = fixture.app();
            let (status, html) = send_raw(app.clone(), loopback(get("/panel", None))).await;
            assert_eq!(status, StatusCode::OK, "{html}");
            let token = panel_meta(&html).expect("the panel supplies its boot token");
            Self {
                app,
                token,
                root,
                _fixture: fixture,
            }
        }

        /// The request the panel's script would send: loopback, this boot's token in the panel
        /// header, and a raw query already carrying its leading `?` (or empty).
        pub(crate) fn request(
            &self,
            query: &str,
            token: Option<&str>,
            remote: bool,
        ) -> Request<Body> {
            let mut request = Request::builder()
                .method("GET")
                .uri(format!("/api/panel/files{query}"));
            if let Some(token) = token {
                request = request.header(PANEL_TOKEN_HEADER, token);
            }
            let mut request = request
                .body(Body::empty())
                .expect("the files request builds");
            if remote {
                request
                    .extensions_mut()
                    .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
                request
            } else {
                loopback(request)
            }
        }

        pub(crate) async fn get(&self, query: &str) -> (StatusCode, Value) {
            send(
                self.app.clone(),
                self.request(query, Some(&self.token), false),
            )
            .await
        }

        pub(crate) async fn get_raw(&self, query: &str) -> (StatusCode, String) {
            send_raw(
                self.app.clone(),
                self.request(query, Some(&self.token), false),
            )
            .await
        }
    }

    pub(crate) fn loopback(mut request: Request<Body>) -> Request<Body> {
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23_456))));
        request
    }

    /// The panel names the workspace by its literal label; no response may carry a host path.

    pub(crate) fn assert_no_host_path(body: &str, root: &Path) {
        let root_text = root.to_str().expect("the fixture root is UTF-8");
        assert!(
            !body.contains(root_text),
            "the body carries the absolute root: {body}"
        );
        let host = root
            .parent()
            .and_then(Path::to_str)
            .expect("the fixture directory is UTF-8");
        assert!(
            !body.contains(host),
            "the body carries the host directory: {body}"
        );
    }

    /// The refusal sentences are this API's own fixed vocabulary: the capability's sentence can
    /// name what the filesystem said, so it never reaches the wire.
    pub(crate) const REFUSAL_SENTENCES: [&str; 5] = [
        "the path must stay inside the workspace",
        "the request named an unknown or malformed parameter",
        "the workspace has no such directory",
        "the path is not a directory",
        "the directory has too many entries to list",
    ];

    /// The preview route shares the panel gate and the one-parameter query, but serves bytes.
    impl FilesApiFixture {
        pub(crate) fn preview_request(
            &self,
            query: &str,
            token: Option<&str>,
            remote: bool,
        ) -> Request<Body> {
            let mut request = Request::builder()
                .method("GET")
                .uri(format!("/api/panel/files/preview{query}"));
            if let Some(token) = token {
                request = request.header(PANEL_TOKEN_HEADER, token);
            }
            let mut request = request
                .body(Body::empty())
                .expect("the preview request builds");
            if remote {
                request
                    .extensions_mut()
                    .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
                request
            } else {
                loopback(request)
            }
        }

        pub(crate) async fn preview_get(&self, query: &str) -> (StatusCode, Value) {
            send(
                self.app.clone(),
                self.preview_request(query, Some(&self.token), false),
            )
            .await
        }

        pub(crate) async fn preview_get_raw(&self, query: &str) -> (StatusCode, String) {
            send_raw(
                self.app.clone(),
                self.preview_request(query, Some(&self.token), false),
            )
            .await
        }
    }
}
