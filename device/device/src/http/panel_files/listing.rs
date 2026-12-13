//! The Files pane's directory listing (`GET /api/panel/files`), plus the strict query and
//! path helpers the preview and diff reads share.
//!
//! One workspace root, relative paths only; the answer carries names, kinds and lengths, never
//! bytes or a host path. `panel_files_api` is `pub(in crate::http)` for the router assembly
//! in `http.rs` (through the `panel_files` aggregator's `pub(super)` re-export, which cannot
//! widen past the item); the shared helpers are `pub(super)` for the sibling slices, except
//! `panel_files_decode`, which `panel_ops_query` in the parent also uses and which is
//! therefore `pub(in crate::http)` too.

use std::net::SocketAddr;
use std::path::{Component, Path};

use axum::extract::{ConnectInfo, RawQuery, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;

use crate::capabilities::files;

use super::super::{error_response, page_api_binding, AppState};

/// `GET /api/panel/files?path=<relative path>`: the Files pane's read-only directory listing.
///
/// The answer names one workspace root by a literal label — never a path — plus a normalized
/// relative path echoed back. Entries come from [`files::list`]: sorted by name, capped at
/// [`files::MAX_LIST_ENTRIES`] with a typed refusal rather than a truncated prefix, and carrying
/// only a name, a kind and a length. File bytes, symlink targets, non-UTF-8 names and every host
/// path stay out of the wire format.
///
/// Loopback and this boot's panel token, like the other panel reads. A query this API cannot parse
/// is its own 400 with the panel's error shape, not the extractor's plain-text rejection.
pub(in crate::http) async fn panel_files_api(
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

    // The only parameter is `path`; an unknown one (the MCP capability's `root`, say) is refused
    // rather than ignored, so no request can even look like it selects another root. The query is
    // decoded strictly: a percent-encoding that is not UTF-8 is a bad request, not a lossy name.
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
        // A NUL cannot name anything on disk; it is a malformed request, not a filesystem refusal.
        return error_response(
            StatusCode::BAD_REQUEST,
            "bad_path",
            Some("the path must stay inside the workspace".to_owned()),
        );
    }

    match files::list(&app.files_root, Path::new(&path)) {
        Ok(entries) => Json(FilesListing {
            root: "workspace",
            path: files_relative_path(Path::new(&path)),
            entries: entries.into_iter().map(FilesEntry::from).collect(),
            truncated: false,
        })
        .into_response(),
        Err(error) => panel_files_refusal(error),
    }
}

/// Parse the Files listing's one parameter from the raw query: `path` once, as strict UTF-8.
///
/// A missing parameter is the root. Anything else — another parameter name (the MCP capability's
/// `root` selector, for one), a duplicate `path`, a malformed `%` escape or a percent-encoded byte
/// sequence that is not UTF-8 — is a bad request, never a silently lossy name.
pub(super) fn panel_files_query(raw: Option<&str>) -> Result<String, ()> {
    let Some(raw) = raw else {
        return Ok(String::new());
    };
    let mut path = None;
    for pair in raw.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if panel_files_decode(key)? != "path" || path.is_some() {
            return Err(());
        }
        path = Some(panel_files_decode(value)?);
    }
    Ok(path.unwrap_or_default())
}

/// Percent-decode one query component as strict UTF-8, with `+` read as a space (form encoding).
pub(in crate::http) fn panel_files_decode(component: &str) -> Result<String, ()> {
    let bytes = component.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => decoded.push(b' '),
            b'%' => {
                let high = *bytes.get(index + 1).ok_or(())?;
                let low = *bytes.get(index + 2).ok_or(())?;
                decoded.push((files_hex(high).ok_or(())? << 4) | files_hex(low).ok_or(())?);
                index += 3;
                continue;
            }
            byte => decoded.push(byte),
        }
        index += 1;
    }
    String::from_utf8(decoded).map_err(|_| ())
}

fn files_hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The wire document: one bounded page of one directory.
#[derive(Serialize)]
struct FilesListing {
    /// Always the literal `workspace`: the panel's V1 listing offers one root and no other.
    root: &'static str,
    /// The normalized relative path the listing is of; `""` is the root itself.
    path: String,
    entries: Vec<FilesEntry>,
    /// Always `false` today. A directory over the cap is refused, never cut; the field is here so a
    /// later page window can report a cut without changing the document's shape.
    truncated: bool,
}

/// One directory entry, as the panel renders it: no bytes, no path, no link target.
#[derive(Serialize)]
struct FilesEntry {
    name: String,
    kind: &'static str,
    len: u64,
}

impl From<files::Entry> for FilesEntry {
    fn from(entry: files::Entry) -> Self {
        Self {
            name: entry.name,
            kind: files_kind(entry.kind),
            len: entry.len,
        }
    }
}

fn files_kind(kind: files::Kind) -> &'static str {
    match kind {
        files::Kind::File => "file",
        files::Kind::Directory => "directory",
        files::Kind::Other => "other",
    }
}

/// The echo path, normalized: only normal components survive [`files::list`]'s validation, and the
/// separators are `/` on every host so the panel reads one spelling.
pub(super) fn files_relative_path(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => part.to_str(),
            // Validation already refused `..` and absolute paths; a `.` is not echoed.
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Map the capability's typed refusal to the panel's error shape. The capability's own sentence is
/// never echoed: it can tell what the filesystem said, while this API's vocabulary is fixed.
fn panel_files_refusal(error: files::FilesError) -> Response {
    use files::FilesError;

    let (status, code, sentence) = match error {
        FilesError::Absolute
        | FilesError::Parent
        | FilesError::OutsideRoot
        | FilesError::AlternateSpelling => (
            StatusCode::BAD_REQUEST,
            "bad_path",
            "the path must stay inside the workspace",
        ),
        FilesError::NonUtf8Name => (
            StatusCode::BAD_REQUEST,
            "invalid_name",
            "a name in the directory cannot be listed",
        ),
        FilesError::NotFound => (
            StatusCode::NOT_FOUND,
            "not_found",
            "the workspace has no such directory",
        ),
        FilesError::NotADirectory => (
            StatusCode::BAD_REQUEST,
            "not_a_directory",
            "the path is not a directory",
        ),
        FilesError::TooManyEntries { .. } => (
            StatusCode::BAD_REQUEST,
            "too_many_entries",
            "the directory has too many entries to list",
        ),
        // A listing reads no file and creates nothing; if one of these ever surfaced it would be a
        // bug. An internal error says so without putting a filesystem detail on the wire.
        FilesError::NotText
        | FilesError::NotAFile
        | FilesError::MissingParent
        | FilesError::NoName
        | FilesError::AlreadyExists
        | FilesError::TooLarge { .. }
        | FilesError::Io(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "files_unavailable",
            "the workspace could not be read",
        ),
    };
    error_response(status, code, Some(sentence.to_owned()))
}

#[cfg(test)]
pub(in crate::http::panel_files) mod tests {
    use super::super::super::*;

    use std::fs;

    use axum::body::Body;
    use axum::http::Request;
    use serde_json::{json, Value};

    use crate::http::tests::{fixture, get, panel_meta, send, send_raw, Fixture};

    pub(in crate::http::panel_files) mod panel_files_api {
        use super::*;

        /// One fixture per test: the app, this boot's panel token, and the workspace the listing is
        /// sandboxed to. Requests are `GET /api/panel/files` with the token in the panel header.
        pub(in crate::http::panel_files) struct FilesApiFixture {
            pub(in crate::http::panel_files) app: Router,
            pub(in crate::http::panel_files) token: String,
            pub(in crate::http::panel_files) root: PathBuf,
            pub(in crate::http::panel_files) _fixture: Fixture,
        }

        impl FilesApiFixture {
            pub(in crate::http::panel_files) async fn new(label: &str) -> Self {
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
            fn request(&self, query: &str, token: Option<&str>, remote: bool) -> Request<Body> {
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

            async fn get(&self, query: &str) -> (StatusCode, Value) {
                send(
                    self.app.clone(),
                    self.request(query, Some(&self.token), false),
                )
                .await
            }

            async fn get_raw(&self, query: &str) -> (StatusCode, String) {
                send_raw(
                    self.app.clone(),
                    self.request(query, Some(&self.token), false),
                )
                .await
            }
        }

        fn loopback(mut request: Request<Body>) -> Request<Body> {
            request
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23_456))));
            request
        }

        /// The panel names the workspace by its literal label; no response may carry a host path.
        pub(in crate::http::panel_files) fn assert_no_host_path(body: &str, root: &Path) {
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
        const REFUSAL_SENTENCES: [&str; 5] = [
            "the path must stay inside the workspace",
            "the request named an unknown or malformed parameter",
            "the workspace has no such directory",
            "the path is not a directory",
            "the directory has too many entries to list",
        ];

        #[tokio::test]
        async fn panel_files_api_requires_panel_token_and_loopback_peer() {
            let fixture = FilesApiFixture::new("panel-files-auth").await;
            let wrong = "0".repeat(64);

            for token in [None, Some(wrong.as_str())] {
                let (status, value) =
                    send(fixture.app.clone(), fixture.request("", token, false)).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
                assert_eq!(value, json!({ "error": "unauthorized" }));
            }

            let (status, value) = send(
                fixture.app.clone(),
                fixture.request("", Some(&fixture.token), true),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{value}");
            assert_eq!(value, json!({ "error": "loopback_only" }));
        }

        #[tokio::test]
        async fn panel_files_api_lists_the_root_sorted_without_absolute_paths() {
            let fixture = FilesApiFixture::new("panel-files-root").await;
            let (status, body) = fixture.get_raw("").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the listing is JSON");

            assert_eq!(value["root"], "workspace");
            assert_eq!(value["path"], "", "the empty path lists the root itself");
            assert_eq!(value["truncated"], false);

            let entries = value["entries"].as_array().expect("the entries array");
            let facts: Vec<(&str, &str, u64)> = entries
                .iter()
                .map(|entry| {
                    (
                        entry["name"].as_str().expect("a name"),
                        entry["kind"].as_str().expect("a kind"),
                        entry["len"].as_u64().expect("a length"),
                    )
                })
                .collect();
            assert_eq!(
                facts,
                vec![
                    ("alpha.txt", "file", 5),
                    ("bravo.txt", "file", 6),
                    ("sub", "directory", 0),
                ],
                "the capability sorts by name and kinds are the wire words: {value}"
            );
            assert_no_host_path(&body, &fixture.root);
            assert!(
                !body.contains('\u{FFFD}'),
                "no replacement character stands in for a name: {body}"
            );
            assert!(
                !body.contains("\"content\""),
                "the listing carries no file bytes: {body}"
            );
        }

        #[tokio::test]
        async fn panel_files_api_lists_a_subdirectory_and_echoes_a_normalised_path() {
            let fixture = FilesApiFixture::new("panel-files-sub").await;

            let (status, value) = fixture.get("?path=sub").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(value["path"], "sub");
            let entries = value["entries"].as_array().expect("the entries array");
            assert_eq!(entries.len(), 1, "{value}");
            assert_eq!(entries[0]["name"], "inner.txt");
            assert_eq!(entries[0]["kind"], "file");
            assert_eq!(entries[0]["len"], 5);

            let (status, value) = fixture.get("?path=./sub/").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            assert_eq!(
                value["path"], "sub",
                "the echo is normalised, not echoed raw"
            );
            assert_eq!(value["entries"][0]["name"], "inner.txt");
        }

        #[tokio::test]
        async fn panel_files_api_refuses_bad_paths_without_host_detail() {
            let fixture = FilesApiFixture::new("panel-files-refusals").await;

            for (query, expected_status, expected_code) in [
                ("?path=..", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=/etc", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=a/../../etc", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=..%2Fetc", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=a%00b", StatusCode::BAD_REQUEST, "bad_path"),
                ("?path=a%FFb", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=%", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=%0", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=%GG", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=sub&path=sub", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=sub&limit=1", StatusCode::BAD_REQUEST, "bad_query"),
                ("?root=shared", StatusCode::BAD_REQUEST, "bad_query"),
                ("?path=missing", StatusCode::NOT_FOUND, "not_found"),
                (
                    "?path=alpha.txt",
                    StatusCode::BAD_REQUEST,
                    "not_a_directory",
                ),
            ] {
                let (status, body) = fixture.get_raw(query).await;
                assert_eq!(status, expected_status, "{query}: {body}");
                let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
                assert_eq!(value["error"], expected_code, "{query}: {value}");
                assert_no_host_path(&body, &fixture.root);
                let detail = value["detail"].as_str().expect("a fixed sentence");
                assert!(
                    REFUSAL_SENTENCES.contains(&detail),
                    "{query}: the capability's own message never reaches the wire: {detail}"
                );
                let mut keys: Vec<&str> = value
                    .as_object()
                    .expect("a refusal object")
                    .keys()
                    .map(String::as_str)
                    .collect();
                keys.sort_unstable();
                assert_eq!(
                    keys,
                    ["detail", "error"],
                    "{query}: the refusal shape is exact: {value}"
                );
            }
        }

        #[cfg(unix)]
        #[tokio::test]
        async fn panel_files_api_refuses_an_escaping_symlink_and_a_non_utf8_name() {
            use std::ffi::OsStr;
            use std::os::unix::ffi::OsStrExt;
            use std::os::unix::fs::symlink;

            let fixture = FilesApiFixture::new("panel-files-hostile").await;
            let outside = fixture._fixture._dir.join("outside");
            fs::create_dir_all(&outside).expect("the outside directory fixture");
            fs::write(outside.join("secret.txt"), b"do not list").expect("the outside secret");
            symlink(&outside, fixture.root.join("escape")).expect("the escaping symlink");
            fs::create_dir(fixture.root.join("odd")).expect("the odd-name directory");
            fs::write(
                fixture
                    .root
                    .join("odd")
                    .join(OsStr::from_bytes(b"bad\xffname")),
                b"x",
            )
            .expect("the non-UTF-8 name fixture");

            // A symlink is listed at its parent as itself; its target is never named or followed.
            let (status, value) = fixture.get("").await;
            assert_eq!(status, StatusCode::OK, "{value}");
            let escape = value["entries"]
                .as_array()
                .expect("the entries array")
                .iter()
                .find(|entry| entry["name"] == "escape")
                .expect("the symlink is listed by its own name");
            assert_eq!(escape["kind"], "other");
            assert_eq!(escape["len"], 0);

            let (status, body) = fixture.get_raw("?path=escape").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "bad_path");
            assert!(
                !body.contains("secret") && !body.contains("outside"),
                "an escaping target is never named: {body}"
            );

            let (status, body) = fixture.get_raw("?path=odd").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "invalid_name");
            assert!(
                !body.contains("bad"),
                "a name that is not UTF-8 is never echoed: {body}"
            );
        }

        #[tokio::test]
        async fn panel_files_api_refuses_a_directory_over_the_cap_instead_of_truncating() {
            let fixture = FilesApiFixture::new("panel-files-cap").await;
            let many = fixture.root.join("many");
            fs::create_dir(&many).expect("the oversized directory fixture");
            for index in 0..=capabilities::files::MAX_LIST_ENTRIES {
                fs::write(many.join(format!("entry-{index:05}.txt")), b"")
                    .expect("an entry fixture");
            }

            let (status, body) = fixture.get_raw("?path=many").await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(value["error"], "too_many_entries");
            assert!(
                value.get("entries").is_none(),
                "a refused listing carries no prefix: {value}"
            );
            assert!(
                !body.contains("entry-"),
                "no partial listing leaks out: {body}"
            );
        }

        #[tokio::test]
        async fn panel_files_api_answer_is_bounded_and_has_no_read_or_write_fields() {
            let fixture = FilesApiFixture::new("panel-files-bounded").await;
            let (status, value) = fixture.get("").await;
            assert_eq!(status, StatusCode::OK, "{value}");

            let object = value.as_object().expect("the answer is an object");
            let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(keys, ["entries", "path", "root", "truncated"]);

            let entries = value["entries"].as_array().expect("the entries array");
            assert!(entries.len() <= capabilities::files::MAX_LIST_ENTRIES);
            for entry in entries {
                let mut keys: Vec<&str> = entry
                    .as_object()
                    .expect("an entry is an object")
                    .keys()
                    .map(String::as_str)
                    .collect();
                keys.sort_unstable();
                assert_eq!(
                    keys,
                    ["kind", "len", "name"],
                    "an entry carries no bytes, path or target: {entry}"
                );
            }
        }

        #[tokio::test]
        async fn panel_files_api_never_lists_or_names_the_shared_root() {
            let mut fixture = fixture("panel-files-shared", None);
            fixture.store.save(&fixture.store.initial()).unwrap();
            let shared = fixture._dir.join("shared");
            fs::create_dir_all(&shared).expect("the shared root fixture");
            fs::write(shared.join("operator-secret.txt"), b"shared bytes")
                .expect("the shared secret fixture");
            fixture.config.files_shared_root = Some(shared.clone());
            fs::write(fixture.config.files_root.join("workspace.txt"), b"here")
                .expect("the workspace fixture");

            let app = fixture.app();
            let (status, html) = send_raw(app.clone(), loopback(get("/panel", None))).await;
            assert_eq!(status, StatusCode::OK, "{html}");
            let token = panel_meta(&html).expect("the panel supplies its boot token");
            let request = |query: &str| {
                let request = Request::builder()
                    .method("GET")
                    .uri(format!("/api/panel/files{query}"))
                    .header(PANEL_TOKEN_HEADER, &token)
                    .body(Body::empty())
                    .expect("the files request builds");
                loopback(request)
            };

            let (status, body) = send_raw(app.clone(), request("")).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert!(
                !body.contains("operator-secret") && !body.contains("shared bytes"),
                "the shared root is neither listed nor read: {body}"
            );
            assert_no_host_path(&body, &fixture.config.files_root);
            assert!(
                !body.contains(shared.to_str().expect("the shared root is UTF-8")),
                "the shared root path is never named: {body}"
            );

            let (status, body) = send_raw(app, request("?root=shared")).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            let value: Value = serde_json::from_str(&body).expect("the refusal is JSON");
            assert_eq!(
                value["error"], "bad_query",
                "a root selector is not a parameter this API accepts"
            );
        }
    }
}
