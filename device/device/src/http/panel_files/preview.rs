//! The Files pane's preview (`GET /api/panel/files/preview`): a read-only, byte-bounded
//! UTF-8 view of one workspace file, behind the listing's loopback and panel-token gate.
//!
//! `PREVIEW_MAX_BYTES` is `pub(super)`: the diff slice reads through the same bound when it
//! falls back from a full read to the preview window.

use std::net::SocketAddr;
use std::path::Path;

use axum::extract::{ConnectInfo, RawQuery, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;

use crate::capabilities::files;

use super::super::{error_response, page_api_binding, AppState};
use super::listing::{files_relative_path, panel_files_query};

/// The largest first-bytes window the panel preview will read. A longer file is shown truncated,
/// never refused: the caller sees `truncated: true` and knows it is not looking at the whole file.
pub(super) const PREVIEW_MAX_BYTES: usize = 64 * 1024;

/// `GET /api/panel/files/preview?path=<relative file>`: a bounded UTF-8 view of one workspace file.
///
/// The answer names the workspace by the literal `workspace` label, never a host path. It carries
/// the normalized relative path, the `utf8` encoding, the byte count, an honest truncation flag and
/// the first-bytes text. No write field and no second byte field exist on this wire shape.
///
/// The gate and query are the listing's: loopback peer, this boot's token, and `path` as the only
/// parameter. A `root` selector is refused rather than ignored, so no request can even look like it
/// picks a second root. A malformed query is this API's own 400, not the extractor's plain text.
pub(in crate::http) async fn panel_files_preview_api(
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

    let path = match panel_files_query(raw.as_deref()) {
        Ok(path) => path,
        Err(()) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "bad_query",
                Some("the request named an unknown or malformed parameter".to_owned()),
            )
        }
    };
    if path.contains('\0') {
        return error_response(
            StatusCode::BAD_REQUEST,
            "bad_path",
            Some("the path must stay inside the workspace".to_owned()),
        );
    }

    match files::read_preview(&app.files_root, Path::new(&path), PREVIEW_MAX_BYTES) {
        Ok(preview) => Json(FilePreview {
            root: "workspace",
            path: files_relative_path(Path::new(&path)),
            encoding: "utf8",
            bytes: preview.bytes,
            truncated: preview.truncated,
            text: preview.text,
        })
        .into_response(),
        Err(error) => panel_files_preview_refusal(error),
    }
}

/// The preview's wire document: one bounded window of one file, never bytes for writing back.
#[derive(Serialize)]
struct FilePreview {
    /// Always the literal `workspace`: the panel's V1 preview offers one root and no other.
    root: &'static str,
    /// The normalized relative path that was previewed; separators are `/` on every host.
    path: String,
    /// Always `utf8`; a file that is not text is refused, not decoded lossily or as base64.
    encoding: &'static str,
    bytes: usize,
    truncated: bool,
    text: String,
}

/// Map the preview's typed refusals to this API's fixed vocabulary. The capability's own sentence
/// can name what the filesystem said, so it never reaches the wire; every refusal is a fixed word
/// and sentence with no host path, byte dump or symlink target.
fn panel_files_preview_refusal(error: files::FilesError) -> Response {
    use files::FilesError;

    let (status, code, sentence) = match error {
        FilesError::Absolute
        | FilesError::Parent
        | FilesError::NonUtf8Name
        | FilesError::AlternateSpelling
        | FilesError::NotAFile => (
            StatusCode::BAD_REQUEST,
            "bad_path",
            "the path must stay inside the workspace",
        ),
        FilesError::OutsideRoot => (
            StatusCode::BAD_REQUEST,
            "outside_workspace",
            "the path resolves outside the workspace",
        ),
        FilesError::NotText => (
            StatusCode::BAD_REQUEST,
            "not_text",
            "the file is not UTF-8 text",
        ),
        FilesError::TooLarge { .. } => (
            StatusCode::BAD_REQUEST,
            "too_large",
            "the file is too large to preview",
        ),
        FilesError::NotFound => (
            StatusCode::NOT_FOUND,
            "not_found",
            "the workspace has no such file",
        ),
        // A preview opens one file and creates nothing; if one of these surfaced it would be a bug.
        // An internal error says so without putting a filesystem detail on the wire.
        FilesError::MissingParent
        | FilesError::NoName
        | FilesError::AlreadyExists
        | FilesError::NotADirectory
        | FilesError::TooManyEntries { .. }
        | FilesError::Io(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "files_unavailable",
            "the workspace could not be read",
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
    use serde_json::{json, Value};

    use crate::http::panel_files::listing::tests::panel_files_api::{
        assert_no_host_path, FilesApiFixture,
    };
    use crate::http::tests::{send, send_raw};

    /// The preview route shares the panel gate and the one-parameter query, but serves bytes.
    impl FilesApiFixture {
        fn preview_request(&self, query: &str, token: Option<&str>, remote: bool) -> Request<Body> {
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

        async fn preview_get(&self, query: &str) -> (StatusCode, Value) {
            send(
                self.app.clone(),
                self.preview_request(query, Some(&self.token), false),
            )
            .await
        }

        async fn preview_get_raw(&self, query: &str) -> (StatusCode, String) {
            send_raw(
                self.app.clone(),
                self.preview_request(query, Some(&self.token), false),
            )
            .await
        }
    }

    /// The preview's own fixed refusal sentences; the capability's words never reach the wire.
    const PREVIEW_REFUSAL_SENTENCES: [&str; 7] = [
        "the path must stay inside the workspace",
        "the request named an unknown or malformed parameter",
        "the path resolves outside the workspace",
        "the file is not UTF-8 text",
        "the file is too large to preview",
        "the workspace has no such file",
        "the workspace could not be read",
    ];

    #[test]
    fn preview_cap_is_sixty_four_kib() {
        assert_eq!(PREVIEW_MAX_BYTES, 64 * 1024);
    }

    #[tokio::test]
    async fn preview_requires_panel_token_and_loopback_peer() {
        let fixture = FilesApiFixture::new("panel-preview-auth").await;
        let wrong = "0".repeat(64);

        for token in [None, Some(wrong.as_str())] {
            let (status, value) = send(
                fixture.app.clone(),
                fixture.preview_request("?path=alpha.txt", token, false),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
            assert_eq!(value, json!({ "error": "unauthorized" }));
        }

        let (status, value) = send(
            fixture.app.clone(),
            fixture.preview_request("?path=alpha.txt", Some(&fixture.token), true),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
        assert_eq!(value, json!({ "error": "loopback_only" }));
    }

    #[tokio::test]
    async fn preview_answers_utf8_text_with_the_documented_shape() {
        let fixture = FilesApiFixture::new("panel-preview-utf8").await;
        fs::write(fixture.root.join("hello.txt"), "hello\n").expect("the text fixture");

        let (status, body) = fixture.preview_get_raw("?path=hello.txt").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let value: Value = serde_json::from_str(&body).expect("the preview is JSON");
        assert_eq!(
            value,
            json!({
                "root": "workspace",
                "path": "hello.txt",
                "encoding": "utf8",
                "bytes": 6,
                "truncated": false,
                "text": "hello\n",
            })
        );
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("the answer is an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["bytes", "encoding", "path", "root", "text", "truncated"]
        );
        assert_no_host_path(&body, &fixture.root);
        assert!(
            !body.contains("write") && !body.contains("content"),
            "a preview carries no write field or second byte field: {body}"
        );
    }

    #[tokio::test]
    async fn preview_echoes_a_normalised_path() {
        let fixture = FilesApiFixture::new("panel-preview-path").await;
        let (status, value) = fixture.preview_get("?path=./sub/inner.txt").await;
        assert_eq!(status, StatusCode::OK, "{value}");
        assert_eq!(value["root"], "workspace");
        assert_eq!(value["path"], "sub/inner.txt");
        assert_eq!(value["text"], "inner");
        assert_eq!(value["bytes"], 5);
        assert_eq!(value["truncated"], false);
    }

    #[tokio::test]
    async fn preview_truncates_a_file_over_the_cap() {
        let fixture = FilesApiFixture::new("panel-preview-cap").await;
        let content = "a".repeat(PREVIEW_MAX_BYTES + 16);
        fs::write(fixture.root.join("big.txt"), &content).expect("the oversized fixture");

        let (status, body) = fixture.preview_get_raw("?path=big.txt").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let value: Value = serde_json::from_str(&body).expect("the preview is JSON");
        assert_eq!(value["path"], "big.txt");
        assert_eq!(value["encoding"], "utf8");
        assert_eq!(value["bytes"], PREVIEW_MAX_BYTES);
        assert_eq!(value["truncated"], true);
        assert_eq!(
            value["text"].as_str().expect("text is a string").len(),
            PREVIEW_MAX_BYTES
        );
        assert_eq!(value["text"], "a".repeat(PREVIEW_MAX_BYTES));
        assert_no_host_path(&body, &fixture.root);
    }

    #[tokio::test]
    async fn preview_refuses_non_utf8_content_as_not_text() {
        let fixture = FilesApiFixture::new("panel-preview-not-text").await;
        fs::write(fixture.root.join("binary.bin"), b"ok\xff\xfe").expect("the binary fixture");

        let (status, body) = fixture.preview_get_raw("?path=binary.bin").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
        assert_eq!(value["error"], "not_text");
        assert!(
            PREVIEW_REFUSAL_SENTENCES.contains(&value["detail"].as_str().expect("a sentence")),
            "the fixed vocabulary is used, not the capability's words: {value}"
        );
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("a refusal object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["detail", "error"], "{value}");
        assert_no_host_path(&body, &fixture.root);
        assert!(!body.contains('\u{FFFD}'), "no byte dump: {body}");
    }

    #[tokio::test]
    async fn preview_refuses_bad_paths_without_host_detail() {
        let fixture = FilesApiFixture::new("panel-preview-refusals").await;

        for (query, expected_status, expected_code) in [
            ("?path=/etc/passwd", StatusCode::BAD_REQUEST, "bad_path"),
            ("?path=..", StatusCode::BAD_REQUEST, "bad_path"),
            ("?path=../alpha.txt", StatusCode::BAD_REQUEST, "bad_path"),
            ("?path=..%2Falpha.txt", StatusCode::BAD_REQUEST, "bad_path"),
            (
                "?path=sub/../../alpha.txt",
                StatusCode::BAD_REQUEST,
                "bad_path",
            ),
            ("?path=a%00b", StatusCode::BAD_REQUEST, "bad_path"),
            ("?path=sub", StatusCode::BAD_REQUEST, "bad_path"),
            ("?path=", StatusCode::BAD_REQUEST, "bad_path"),
            ("?path=a%FFb", StatusCode::BAD_REQUEST, "bad_query"),
            ("?path=%", StatusCode::BAD_REQUEST, "bad_query"),
            ("?path=%GG", StatusCode::BAD_REQUEST, "bad_query"),
            (
                "?path=alpha.txt&path=bravo.txt",
                StatusCode::BAD_REQUEST,
                "bad_query",
            ),
            (
                "?path=alpha.txt&limit=1",
                StatusCode::BAD_REQUEST,
                "bad_query",
            ),
            ("?root=shared", StatusCode::BAD_REQUEST, "bad_query"),
            ("?path=missing.txt", StatusCode::NOT_FOUND, "not_found"),
        ] {
            let (status, body) = fixture.preview_get_raw(query).await;
            assert_eq!(status, expected_status, "{query}: {body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], expected_code, "{query}: {value}");
            assert_no_host_path(&body, &fixture.root);
            let detail = value["detail"].as_str().expect("a fixed sentence");
            assert!(
                PREVIEW_REFUSAL_SENTENCES.contains(&detail),
                "{query}: the fixed vocabulary is used: {detail}"
            );
            let mut keys: Vec<&str> = value
                .as_object()
                .expect("a refusal object")
                .keys()
                .map(String::as_str)
                .collect();
            keys.sort_unstable();
            assert_eq!(keys, ["detail", "error"], "{query}: {value}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn preview_refuses_an_escaping_symlink_without_naming_its_target() {
        use std::os::unix::fs::symlink;

        let fixture = FilesApiFixture::new("panel-preview-symlink").await;
        let outside = fixture._fixture._dir.join("outside");
        fs::create_dir_all(&outside).expect("the outside directory fixture");
        fs::write(outside.join("secret.txt"), b"do not read").expect("the outside secret");
        symlink(outside.join("secret.txt"), fixture.root.join("escape"))
            .expect("the escaping file symlink");

        let (status, body) = fixture.preview_get_raw("?path=escape").await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
        assert_eq!(value["error"], "outside_workspace");
        assert!(
            !body.contains("secret.txt")
                && !body.contains(outside.to_str().expect("the outside path is UTF-8")),
            "the escaping target is never named: {body}"
        );
        assert_no_host_path(&body, &fixture.root);
    }

    fn loopback(mut request: Request<Body>) -> Request<Body> {
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23_456))));
        request
    }
}
