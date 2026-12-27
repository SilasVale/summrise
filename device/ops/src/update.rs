//! Local update status and rollback through the loopback update API (`/api/local/update` and
//! `/api/local/update/rollback`) with the same-origin `Origin` header.
//!
//! `update rollback` is safe as a detached SYSTEM task action: it performs the POST, builds one
//! result document and writes it atomically to `--result` (even on failure), then prints the same
//! document. Exit 0 only when the POST returned 2xx with a JSON object; a non-2xx answer is exit 3;
//! a transport error is exit 4. A failed result-file write turns a success into exit 4.

// Windows-only helpers are dead code on non-Windows builds; the library still compiles and
// tests there, and the CLI reports `unsupported_platform`.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use std::path::Path;

use serde_json::{json, Map, Value};

use crate::error::{ok, CliError, CliResult};
use crate::fsops::write_json_atomic;
use crate::timeutil::{now_iso_utc, now_unix_ms};

/// The rollback POST timeout (the old script used 30 s).
pub const ROLLBACK_TIMEOUT_MS: u64 = 30_000;
/// The status/GET timeout (the old script used 15 s).
pub const STATUS_TIMEOUT_MS: u64 = 15_000;
const BODY_CAP: usize = 1_048_576;

fn base_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn body_text(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() > 300 {
        one_line.chars().take(300).collect::<String>() + "…"
    } else {
        one_line
    }
}

/// The server's `{"error":{"code","message"}}` (or bare `code`/`message`), as an error object.
fn api_error(body: &[u8], status: u16) -> Value {
    if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(body) {
        if let Some(Value::Object(error)) = map.get("error") {
            let code = error
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("http_error");
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the local API refused the request");
            return json!({ "code": code, "message": message });
        }
        if let Some(code) = map.get("code").and_then(Value::as_str) {
            let message = map
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("the local API answered HTTP {status}"));
            return json!({ "code": code, "message": message });
        }
    }
    let text = body_text(body);
    json!({
        "code": "http_error",
        "message": if text.is_empty() {
            format!("the local API answered HTTP {status} without a body")
        } else {
            format!("HTTP {status}: {text}")
        },
    })
}

fn parse_object(body: &[u8]) -> Option<Map<String, Value>> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

/// `update status --port N`: GET `/api/local/update` with Origin. The endpoint's object is merged
/// into the document with `ok:true` and `http`; a non-2xx answer is exit 3 (refused), a transport
/// failure is exit 4.
pub fn status(port: u16) -> CliResult<Value> {
    #[cfg(not(windows))]
    {
        let _ = port;
        Err(CliError::unsupported("update status"))
    }
    #[cfg(windows)]
    {
        let base = base_url(port);
        let url = format!("{base}/api/local/update");
        let response = crate::http::fetch(
            "GET",
            &url,
            Some(&base),
            &[],
            None,
            STATUS_TIMEOUT_MS,
            BODY_CAP,
        )?;
        let map = parse_object(&response.body);
        if (200..300).contains(&response.status) {
            match map {
                Some(mut map) => {
                    map.insert("ok".to_owned(), Value::Bool(true));
                    map.insert("http".to_owned(), json!(response.status));
                    map.insert("status".to_owned(), json!("ok"));
                    Ok(Value::Object(map))
                }
                None => Err(CliError::failure(
                    "invalid_response",
                    format!(
                        "GET {url} answered HTTP {} without a JSON object: {}",
                        response.status,
                        body_text(&response.body)
                    ),
                )
                .with_extra(json!({ "http": response.status, "status": "invalid_response" }))),
            }
        } else {
            Err(CliError::refused(
                "http_error",
                format!(
                    "GET {url} answered HTTP {}: {}",
                    response.status,
                    body_text(&response.body)
                ),
            )
            .with_extra(json!({
                "http": response.status,
                "status": "http_error",
                "api": map.map(Value::Object).unwrap_or(Value::Null),
            })))
        }
    }
}

/// `update rollback --port N [--result PATH]`: POST `/api/local/update/rollback` with Origin and
/// `{}`, write the result atomically to `--result` if given (even on error), and return
/// `(document, exit_code)`.
pub fn rollback(port: u16, result: Option<&Path>) -> (Value, i32) {
    #[cfg(not(windows))]
    {
        let _ = port;
        let error = CliError::unsupported("update rollback");
        let mut document = error.document();
        add_timing(&mut document);
        finalize_result(document, result, crate::error::EXIT_FAILURE)
    }
    #[cfg(windows)]
    {
        let base = base_url(port);
        let url = format!("{base}/api/local/update/rollback");
        let response = crate::http::fetch(
            "POST",
            &url,
            Some(&base),
            &[("Content-Type".to_owned(), "application/json".to_owned())],
            Some(b"{}"),
            ROLLBACK_TIMEOUT_MS,
            BODY_CAP,
        );
        let (mut document, exit) = match response {
            Ok(response) => {
                let map = parse_object(&response.body);
                if (200..300).contains(&response.status) {
                    match map {
                        Some(map) => {
                            let mut document = Map::new();
                            document.insert("ok".into(), Value::Bool(true));
                            let status = map
                                .get("status")
                                .and_then(Value::as_str)
                                .unwrap_or("ok")
                                .to_owned();
                            document.insert("status".into(), json!(status));
                            if let Some(version) = map.get("version").cloned() {
                                document.insert("version".into(), version);
                            }
                            document.insert("http".into(), json!(response.status));
                            document.insert("http_status".into(), json!(response.status));
                            for (key, value) in map {
                                if !matches!(key.as_str(), "ok" | "status" | "version") {
                                    document.insert(key, value);
                                }
                            }
                            (Value::Object(document), crate::error::EXIT_OK)
                        }
                        None => (
                            json!({
                                "ok": false,
                                "status": "invalid_response",
                                "http": response.status,
                                "http_status": response.status,
                                "error": {
                                    "code": "invalid_response",
                                    "message": format!(
                                        "POST {url} answered HTTP {} without a JSON object: {}",
                                        response.status,
                                        body_text(&response.body)
                                    ),
                                },
                            }),
                            crate::error::EXIT_FAILURE,
                        ),
                    }
                } else {
                    let mut document = Map::new();
                    document.insert("ok".into(), Value::Bool(false));
                    document.insert("status".into(), json!("http_error"));
                    document.insert("http".into(), json!(response.status));
                    document.insert("http_status".into(), json!(response.status));
                    let error = api_error(&response.body, response.status);
                    if let Some(map) = map {
                        for (key, value) in map {
                            if !matches!(key.as_str(), "ok" | "status" | "http" | "error") {
                                document.insert(key, value);
                            }
                        }
                    }
                    document.insert("error".into(), error);
                    (Value::Object(document), crate::error::EXIT_REFUSED)
                }
            }
            Err(error) => (
                json!({
                    "ok": false,
                    "status": "transport_error",
                    "http": null,
                    "http_status": null,
                    "error": { "code": error.code, "message": error.message },
                }),
                crate::error::EXIT_FAILURE,
            ),
        };
        add_timing(&mut document);
        finalize_result(document, result, exit)
    }
}

fn add_timing(document: &mut Value) {
    if let Value::Object(map) = document {
        map.insert("at".to_owned(), json!(now_iso_utc()));
        map.insert("at_ms".to_owned(), json!(now_unix_ms()));
    }
}

/// Write the result file when asked (even for a failed operation) and adjust the document/exit if
/// that write failed.
fn finalize_result(mut document: Value, result: Option<&Path>, exit: i32) -> (Value, i32) {
    let Some(path) = result else {
        return (document, exit);
    };
    match write_json_atomic(path, &document) {
        Ok(()) => (document, exit),
        Err(error) => {
            if let Value::Object(map) = &mut document {
                map.insert("ok".to_owned(), Value::Bool(false));
                map.insert(
                    "error".to_owned(),
                    json!({
                        "code": "result_write_failed",
                        "message": format!("cannot write --result {}: {error}", path.display()),
                    }),
                );
                map.insert("result_write_failed".to_owned(), Value::Bool(true));
            }
            (document, crate::error::EXIT_FAILURE)
        }
    }
}

/// The `update status` document helper for tests.
pub fn ok_document(mut map: Map<String, Value>, http_status: u16) -> Value {
    map.insert("ok".to_owned(), Value::Bool(true));
    map.insert("http".to_owned(), json!(http_status));
    ok(Value::Object(map))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_error_extracts_the_server_error_object() {
        let body = br#"{"error":{"code":"no_previous_version","message":"there is no previous version to roll back to"}}"#;
        let error = api_error(body, 409);
        assert_eq!(error["code"], json!("no_previous_version"));
        assert_eq!(
            error["message"],
            json!("there is no previous version to roll back to")
        );

        let plain = api_error(b"not json", 500);
        assert_eq!(plain["code"], json!("http_error"));
        assert!(plain["message"].as_str().unwrap().contains("HTTP 500"));
    }

    #[test]
    fn result_file_is_written_even_for_failures_and_plain_error_when_unwritable() {
        let dir = std::env::temp_dir().join(format!(
            "summrise-ops-update-{}-{}",
            std::process::id(),
            now_unix_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let result = dir.join("rollback.json");
        let failed_doc = json!({
            "ok": false,
            "status": "http_error",
            "http": 409,
            "error": { "code": "no_previous_version", "message": "x" },
        });
        let (document, exit) = finalize_result(failed_doc.clone(), Some(&result), 3);
        assert_eq!(exit, 3);
        assert_eq!(document, failed_doc);
        let text = std::fs::read_to_string(&result).unwrap();
        assert_eq!(
            text,
            format!("{}\n", serde_json::to_string(&failed_doc).unwrap())
        );

        // An unwritable result path turns success into failure.
        let bad = dir.join("no-such-dir").join("result.json");
        let (document, exit) = finalize_result(
            json!({ "ok": true, "status": "rollback_handed_off" }),
            Some(&bad),
            0,
        );
        assert_eq!(exit, 4);
        assert_eq!(document["ok"], json!(false));
        assert_eq!(document["error"]["code"], json!("result_write_failed"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ok_document_shape() {
        let mut map = Map::new();
        map.insert("current".into(), json!({"version": "2.2.16"}));
        let document = ok_document(map, 200);
        assert_eq!(document["ok"], json!(true));
        assert_eq!(document["http"], json!(200));
        assert_eq!(document["current"]["version"], json!("2.2.16"));
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_update_is_unsupported() {
        assert_eq!(status(18080).unwrap_err().code, "unsupported_platform");
        let (document, exit) = rollback(18080, None);
        assert_eq!(exit, 4);
        assert_eq!(document["error"]["code"], json!("unsupported_platform"));
    }
}
