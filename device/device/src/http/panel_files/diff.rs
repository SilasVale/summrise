//! The Files pane's diff (`GET /api/panel/files/diff`): a read-only, bounded before/after
//! view of one workspace file, attributed to the work session whose pre-write baseline this
//! boot captured.
//!
//! The handler is `pub(in crate::http)` for the router assembly in `http.rs` (through the
//! `panel_files` aggregator's re-export). The query decode and path echo are the listing slice's shared
//! helpers; the read bound is the preview slice's constant.

use std::net::SocketAddr;
use std::path::Path;

use axum::extract::{ConnectInfo, RawQuery, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::capabilities::files;
use crate::files_baseline::{diff_text, DiffError};
use crate::panel_file_diff::project_diff;

use super::super::{error_response, page_api_binding, AppState};
use super::listing::{files_relative_path, panel_files_decode};
use super::preview::PREVIEW_MAX_BYTES;

/// At most this many rendered lines in a diff view. `truncated` says when either this budget or a
/// 64 KiB side cut the answer; the query never lets a caller raise the cap.
const DIFF_MAX_LINES: usize = 200;

/// The longest accepted session id. Real work ids are short; the literal `machine` names an
/// unattributed write. A bounded, printable id cannot become a path or a second query selector.
const DIFF_SESSION_MAX_BYTES: usize = 128;

/// Parse the diff's two parameters from the raw query, strictly. This reuses the listing's decoder,
/// so a bad `%` escape or a non-UTF-8 byte is refused the same way; a `path` key is handled exactly
/// as the preview handles it. `session` is mandatory, and any other key — notably the MCP
/// capability's `root` selector — or a duplicate key is refused rather than ignored.
fn panel_files_diff_query(raw: Option<&str>) -> Result<(String, String), ()> {
    let raw = raw.ok_or(())?;
    let mut path = None;
    let mut session = None;
    for pair in raw.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match panel_files_decode(key)? {
            key if key == "path" => {
                if path.is_some() {
                    return Err(());
                }
                path = Some(panel_files_decode(value)?);
            }
            key if key == "session" => {
                if session.is_some() {
                    return Err(());
                }
                session = Some(panel_files_decode(value)?);
            }
            _ => return Err(()),
        }
    }
    Ok((path.unwrap_or_default(), session.ok_or(())?))
}

/// Whether a session selector is the literal `machine` or a bounded printable id. The characters
/// are deliberately a small grammar: it is an attribution key, never a path or a free-form string
/// that could be reflected into an error sentence.
fn valid_diff_session(session: &str) -> bool {
    if session == "machine" {
        return true;
    }
    !session.is_empty()
        && session.len() <= DIFF_SESSION_MAX_BYTES
        && session
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// `GET /api/panel/files/diff?path=<relative file>&session=<id|machine>`: the bounded before/after
/// view of one workspace file, attributed to the work session that made the write.
///
/// The answer carries the normalized relative path and the session it was asked for, never a host
/// path or a captured byte in an error. A session other than the one that captured the baseline is
/// indistinguishable from a missing baseline: 404 `no_baseline` with zero diff bytes. Every other
/// refusal is the preview's fixed vocabulary with a next-action sentence and no `lines` field.
pub(in crate::http) async fn panel_files_diff_api(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    RawQuery(raw): RawQuery,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }

    let (path, session) = match panel_files_diff_query(raw.as_deref()) {
        Ok(parsed) => parsed,
        Err(()) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "bad_query",
                Some(
                    "send only path and one bounded printable session parameter and retry"
                        .to_owned(),
                ),
            )
        }
    };
    if path.contains('\0') {
        return error_response(
            StatusCode::BAD_REQUEST,
            "bad_path",
            Some("use a relative path inside the workspace and retry".to_owned()),
        );
    }
    if !valid_diff_session(&session) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "bad_query",
            Some("the session must be a short printable id or the literal machine".to_owned()),
        );
    }

    // The lookup key is the decoded relative path — the same string the write seam captured —
    // paired with the requested session. A different session cannot name another session's bytes.
    let Some(baseline) = app.baselines.get(&session, &path) else {
        return error_response(
            StatusCode::NOT_FOUND,
            "no_baseline",
            Some(
                "there is no baseline for this session in this boot; write the file in this session and retry"
                    .to_owned(),
            ),
        );
    };

    // The after side uses the same bounded, containment-checked read the MCP capability uses.
    // `read` refuses an over-cap file, so take the preview's bounded window in that case and carry
    // its honest truncation flag forward; without it a large current file with few changed lines
    // would be presented as a complete, unqualified diff (review A1).
    let (after, after_truncated) =
        match files::read(&app.files_root, Path::new(&path), PREVIEW_MAX_BYTES) {
            Ok(bytes) => (bytes, false),
            Err(files::FilesError::TooLarge { .. }) => {
                match files::read_preview(&app.files_root, Path::new(&path), PREVIEW_MAX_BYTES) {
                    Ok(preview) => (preview.text.into_bytes(), true),
                    Err(error) => return panel_files_diff_refusal(error),
                }
            }
            Err(error) => return panel_files_diff_refusal(error),
        };

    // An `existed: false` baseline is a first write: give the engine `None` so the view says
    // `new_file` with all-Added lines, not an existing-empty-file modification (review A2).
    let before = baseline.existed.then_some(&baseline);
    let diff = match diff_text(before, &after, DIFF_MAX_LINES) {
        Ok(diff) => diff,
        Err(DiffError::NotText) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "not_text",
                Some(
                    "the baseline or current file is not UTF-8 text; use a text file and retry"
                        .to_owned(),
                ),
            )
        }
    };

    Json(project_diff(
        files_relative_path(Path::new(&path)),
        session,
        true,
        diff,
        after_truncated,
    ))
    .into_response()
}

/// Map the after-side read's typed refusals to the same fixed vocabulary as the preview. The
/// capability's own sentence is never echoed: every one of these is a fixed word and a next-action
/// sentence with no host path, line text or raw byte.
fn panel_files_diff_refusal(error: files::FilesError) -> Response {
    use files::FilesError;

    let (status, code, sentence) = match error {
        FilesError::Absolute
        | FilesError::Parent
        | FilesError::NonUtf8Name
        | FilesError::AlternateSpelling
        | FilesError::NotAFile => (
            StatusCode::BAD_REQUEST,
            "bad_path",
            "use a relative path inside the workspace and retry",
        ),
        FilesError::OutsideRoot => (
            StatusCode::BAD_REQUEST,
            "outside_workspace",
            "use a path inside the workspace and retry",
        ),
        FilesError::NotText => (
            StatusCode::BAD_REQUEST,
            "not_text",
            "the baseline or current file is not UTF-8 text; use a text file and retry",
        ),
        FilesError::TooLarge { .. } => (
            StatusCode::BAD_REQUEST,
            "too_large",
            "the file is too large to read; use a smaller file and retry",
        ),
        FilesError::NotFound => (
            StatusCode::NOT_FOUND,
            "not_found",
            "the workspace has no such file; check the path and retry",
        ),
        FilesError::MissingParent
        | FilesError::NoName
        | FilesError::AlreadyExists
        | FilesError::NotADirectory
        | FilesError::TooManyEntries { .. }
        | FilesError::Io(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "files_unavailable",
            "the workspace could not be read; retry later",
        ),
    };
    error_response(status, code, Some(sentence.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::super::super::*;
    use super::*;

    use std::fs;

    use axum::body::Body;
    use axum::http::Request;
    use serde_json::Value;

    use std::sync::Arc;

    use super::super::preview::PREVIEW_MAX_BYTES;
    use crate::http::tests::{fixture, get, panel_meta, send_raw, Fixture};

    /// The bounded diff endpoint: the preview's gate and containment, plus a mandatory `session`
    /// selector. The baseline store is injected into the exact router the requests hit, so these
    /// tests exercise the real handler over HTTP rather than a projection helper.
    mod panel_files_diff_api {
        use super::*;

        fn loopback(mut request: Request<Body>) -> Request<Body> {
            request
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23_456))));
            request
        }

        struct DiffApiFixture {
            app: Router,
            token: String,
            root: PathBuf,
            baselines: Arc<Baselines>,
            _fixture: Fixture,
        }

        impl DiffApiFixture {
            async fn new(label: &str) -> Self {
                let fixture = fixture(label, None);
                fixture.store.save(&fixture.store.initial()).unwrap();
                let root = fixture.config.files_root.clone();
                fs::create_dir(root.join("notes")).expect("the diff notes directory");
                fs::write(root.join("hello.txt"), b"old line\nhello again\n")
                    .expect("the diff file fixture");
                let baselines = Arc::new(Baselines::new());
                let app = router_with_browser(
                    &fixture.config,
                    fixture.store.clone(),
                    terminal::Limits::default(),
                    None,
                    None,
                    None,
                    restart::none(),
                    Arc::new(PluginHost::load(&fixture.config.data)),
                    None,
                    None,
                    "test",
                    None,
                    Some(Arc::clone(&baselines)),
                    None,
                )
                .0;
                let (status, html) = send_raw(app.clone(), loopback(get("/panel", None))).await;
                assert_eq!(status, StatusCode::OK, "{html}");
                let token = panel_meta(&html).expect("the panel supplies its boot token");
                Self {
                    app,
                    token,
                    root,
                    baselines,
                    _fixture: fixture,
                }
            }

            fn capture(&self, session: &str, path: &str, text: &str, truncated: bool) {
                self.baselines
                    .capture(session, path, text.as_bytes(), true, truncated);
            }

            fn capture_new(&self, session: &str, path: &str) {
                self.baselines.capture(session, path, b"", false, false);
            }

            fn request(&self, query: &str, token: Option<&str>, remote: bool) -> Request<Body> {
                let mut request = Request::builder()
                    .method("GET")
                    .uri(format!("/api/panel/files/diff{query}"));
                if let Some(token) = token {
                    request = request.header(PANEL_TOKEN_HEADER, token);
                }
                let mut request = request
                    .body(Body::empty())
                    .expect("the diff request builds");
                if remote {
                    request
                        .extensions_mut()
                        .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
                    request
                } else {
                    loopback(request)
                }
            }

            async fn get_raw(&self, query: &str) -> (StatusCode, String) {
                send_raw(
                    self.app.clone(),
                    self.request(query, Some(&self.token), false),
                )
                .await
            }
        }

        /// A refusal carries only the fixed error word and its next-action sentence: no line text,
        /// no `lines` field, no normalized path and no host path.
        fn assert_no_diff_bytes(body: &str, secret: &str, root: &Path) {
            assert!(
                !body.contains(secret),
                "a refusal never carries line text: {body}"
            );
            assert!(
                !body.contains("\"lines\""),
                "a refusal carries no diff lines: {body}"
            );
            let root_text = root.to_str().expect("the fixture root is UTF-8");
            assert!(
                !body.contains(root_text),
                "a refusal names no host root: {body}"
            );
        }

        #[test]
        fn diff_max_lines_is_two_hundred() {
            assert_eq!(DIFF_MAX_LINES, 200);
        }

        #[tokio::test]
        async fn a_diff_without_a_baseline_is_an_honest_refusal() {
            let fixture = DiffApiFixture::new("panel-diff-no-baseline").await;
            let (status, body) = fixture.get_raw("?path=hello.txt&session=w-a").await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "no_baseline");
            let mut keys = value
                .as_object()
                .expect("an object")
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            keys.sort_unstable();
            assert_eq!(keys, ["detail", "error"], "{body}");
            assert!(
                value["detail"]
                    .as_str()
                    .expect("a next-action sentence")
                    .len()
                    > 20
            );
            assert_no_diff_bytes(&body, "old line", &fixture.root);
        }

        #[tokio::test]
        async fn a_diff_request_for_another_session_returns_no_baseline_and_no_bytes() {
            let fixture = DiffApiFixture::new("panel-diff-cross-session").await;
            const SECRET: &str = "SESSION_ALPHA_PRIVATE_LINE";
            fixture.capture("w-a", "notes/cross.txt", SECRET, false);
            fs::write(fixture.root.join("notes/cross.txt"), b"current line\n")
                .expect("the current file fixture");

            let (status, body) = fixture.get_raw("?path=notes/cross.txt&session=w-b").await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "no_baseline");
            assert!(!body.contains(SECRET), "another session's bytes never leak");
            assert!(
                !body.contains("cross.txt"),
                "another session's path never leaks"
            );
            assert_no_diff_bytes(&body, SECRET, &fixture.root);

            // The owning session does get its own diff: the baseline exists, it is simply not
            // visible to a request carrying a different session id.
            let (status, body) = fixture.get_raw("?path=notes/cross.txt&session=w-a").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(body.contains(SECRET), "{body}");
        }

        #[tokio::test]
        async fn an_over_cap_diff_is_truncated_and_says_so() {
            let fixture = DiffApiFixture::new("panel-diff-line-cap").await;
            let before = (1..=205)
                .map(|line| format!("old {line}\n"))
                .collect::<String>();
            let after = (1..=205)
                .map(|line| format!("new {line}\n"))
                .collect::<String>();
            fixture
                .baselines
                .capture("w-a", "many.txt", before.as_bytes(), true, false);
            fs::write(fixture.root.join("many.txt"), after.as_bytes())
                .expect("the many-line current file");

            let (status, body) = fixture.get_raw("?path=many.txt&session=w-a").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the diff is JSON");
            assert_eq!(value["schema_version"], 1);
            assert_eq!(value["baseline"], "available");
            assert_eq!(value["new_file"], false);
            assert_eq!(value["truncated"], true, "the 200-line budget cut the view");
            let lines = value["lines"].as_array().expect("a line list");
            assert_eq!(lines.len(), DIFF_MAX_LINES);
            assert!(lines.iter().all(|line| matches!(
                line["kind"].as_str(),
                Some("context") | Some("added") | Some("removed")
            )));
        }

        #[tokio::test]
        async fn a_large_current_file_is_truncated_even_with_few_lines() {
            let fixture = DiffApiFixture::new("panel-diff-after-cap").await;
            fixture.capture("w-a", "big-now.txt", "old line\n", false);
            let big = format!("new line\n{}", "x".repeat(PREVIEW_MAX_BYTES + 1024));
            fs::write(fixture.root.join("big-now.txt"), big.as_bytes())
                .expect("the over-cap current file");

            let (status, body) = fixture.get_raw("?path=big-now.txt&session=w-a").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the diff is JSON");
            let lines = value["lines"].as_array().expect("a line list");
            assert!(lines.len() < 10, "few lines: {body}");
            assert_eq!(
                value["truncated"], true,
                "the after-side read cap must be OR-ed into the view"
            );
        }

        #[tokio::test]
        async fn a_first_write_baseline_is_reported_as_a_new_file() {
            let fixture = DiffApiFixture::new("panel-diff-new-file").await;
            fixture.capture_new("w-a", "created.txt");
            fs::write(fixture.root.join("created.txt"), b"first line\n")
                .expect("the first version of the file");

            let (status, body) = fixture.get_raw("?path=created.txt&session=w-a").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the diff is JSON");
            assert_eq!(value["baseline"], "available");
            assert_eq!(
                value["new_file"], true,
                "an existed:false baseline is a new file"
            );
            let lines = value["lines"].as_array().expect("a line list");
            assert_eq!(lines[0]["kind"], "added");
            assert_eq!(lines[0]["text"], "first line");
        }

        #[tokio::test]
        async fn a_diff_refuses_non_utf8_content_without_leaking_bytes() {
            let fixture = DiffApiFixture::new("panel-diff-not-text").await;
            fixture.capture("w-a", "notes/binary.bin", "old line\n", false);
            fs::write(fixture.root.join("notes/binary.bin"), [0xff, 0xfe, 0x80])
                .expect("the binary current file");

            let (status, body) = fixture.get_raw("?path=notes/binary.bin&session=w-a").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "not_text");
            assert!(!body.contains("255") && !body.contains("254") && !body.contains("128"));
            assert_no_diff_bytes(&body, "old line", &fixture.root);
        }

        #[tokio::test]
        async fn a_diff_requires_a_bounded_printable_session() {
            let fixture = DiffApiFixture::new("panel-diff-session").await;
            for query in [
                "?path=hello.txt",
                "?path=hello.txt&session=",
                "?path=hello.txt&session=w%20a",
                "?path=hello.txt&session=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            ] {
                let (status, body) = fixture.get_raw(query).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
                let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
                assert_eq!(value["error"], "bad_query", "{body}");
                assert_no_diff_bytes(&body, "old line", &fixture.root);
            }
            fixture.capture("machine", "hello.txt", "old line\n", false);
            let (status, body) = fixture.get_raw("?path=hello.txt&session=machine").await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }

        #[tokio::test]
        async fn the_diff_route_requires_loopback_and_the_panel_token() {
            let fixture = DiffApiFixture::new("panel-diff-auth").await;
            let (status, body) = send_raw(
                fixture.app.clone(),
                fixture.request("?path=hello.txt&session=w-a", None, false),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "unauthorized");
            assert_no_diff_bytes(&body, "old line", &fixture.root);

            let (status, body) = send_raw(
                fixture.app.clone(),
                fixture.request("?path=hello.txt&session=w-a", Some(&fixture.token), true),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "loopback_only");
            assert_no_diff_bytes(&body, "old line", &fixture.root);
        }

        #[tokio::test]
        async fn a_root_selector_is_refused() {
            let fixture = DiffApiFixture::new("panel-diff-root").await;
            for query in [
                "?path=hello.txt&session=w-a&root=shared",
                "?root=shared",
                "?path=hello.txt&path=other.txt&session=w-a",
            ] {
                let (status, body) = fixture.get_raw(query).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
                let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
                assert_eq!(value["error"], "bad_query", "{body}");
                assert_no_diff_bytes(&body, "old line", &fixture.root);
            }
        }
    }
}
