//! `page check`: fetch the local page and evaluate `KEY=LITERAL` markers on the device, so the
//! full HTML never has to cross the MCP frame cap. The check passes only on HTTP 200 with every
//! marker present; a transport/API failure is exit 4, a status/marker mismatch is exit 3.

// Windows-only helpers are dead code on non-Windows builds; the library still compiles and
// tests there, and the CLI reports `unsupported_platform`.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use serde_json::{Map, Value};

use crate::error::{ok, CliError, CliResult};

/// Parse `--marker KEY=LITERAL` values. The split is at the first `=`; the literal may itself
/// contain `=` and is never trimmed.
pub fn parse_markers(raw: &[String]) -> CliResult<Vec<(String, String)>> {
    let mut markers = Vec::with_capacity(raw.len());
    for entry in raw {
        let Some((key, literal)) = entry.split_once('=') else {
            return Err(CliError::usage(
                "invalid_marker",
                format!("--marker must be KEY=LITERAL, got {entry:?}"),
            ));
        };
        if key.is_empty() {
            return Err(CliError::usage(
                "invalid_marker",
                format!("--marker {entry:?} has an empty key"),
            ));
        }
        markers.push((key.to_owned(), literal.to_owned()));
    }
    Ok(markers)
}

/// Byte substring search (markers are literal bytes of the page).
pub fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// Evaluate parsed markers against a body: the key->bool map and the missing keys in marker order.
pub fn evaluate_markers(
    markers: &[(String, String)],
    body: &[u8],
) -> (Map<String, Value>, Vec<String>) {
    let mut present = Map::new();
    let mut missing = Vec::new();
    for (key, literal) in markers {
        let found = contains_bytes(body, literal.as_bytes());
        present.insert(key.clone(), Value::Bool(found));
        if !found {
            missing.push(key.clone());
        }
    }
    (present, missing)
}

/// The `Origin` header for a loopback page URL (`http://127.0.0.1:<port>`); the local page and its
/// panel gate are same-origin. Non-loopback URLs get no Origin header.
fn origin_for_loopback(url: &str) -> Option<String> {
    let parts = crate::http::url_parts(url).ok()?;
    if parts.loopback {
        Some(format!("{}://{}:{}", parts.scheme, parts.host, parts.port))
    } else {
        None
    }
}

/// `page check --url URL --marker KEY=LITERAL [--marker ...] [--timeout-ms N]`.
pub fn check(url: &str, markers: &[String], timeout_ms: u64) -> CliResult<Value> {
    let parsed = parse_markers(markers)?;
    #[cfg(not(windows))]
    {
        let _ = (url, timeout_ms, &parsed);
        Err(CliError::unsupported("page check"))
    }
    #[cfg(windows)]
    {
        let origin = origin_for_loopback(url);
        let response = crate::http::fetch(
            "GET",
            url,
            origin.as_deref(),
            &[],
            None,
            timeout_ms,
            crate::http::PAGE_BODY_CAP,
        )?;
        let bytes = response.body.len();
        let (markers_present, missing) = evaluate_markers(&parsed, &response.body);
        let passed = response.status == 200 && missing.is_empty();
        let document = serde_json::json!({
            "status": response.status,
            "bytes": bytes,
            "markers": markers_present,
            "missing": missing,
        });
        if passed {
            Ok(ok(document))
        } else {
            let message = if response.status != 200 {
                format!("page answered HTTP {}, expected 200", response.status)
            } else {
                format!("page markers missing: {}", missing.join(", "))
            };
            Err(CliError::refused("page_check_failed", message).with_extra(document))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn markers_split_at_the_first_equals() {
        let parsed = parse_markers(&["a=b=c".into(), "literal=中文".into()]).unwrap();
        assert_eq!(
            parsed,
            vec![
                ("a".to_owned(), "b=c".to_owned()),
                ("literal".to_owned(), "中文".to_owned()),
            ]
        );
        assert_eq!(parse_markers(&["novalue".into()]).unwrap_err().exit, 2);
        assert_eq!(parse_markers(&["=x".into()]).unwrap_err().exit, 2);
    }

    #[test]
    fn markers_evaluate_literals_in_order() {
        let body = "<html><title>Summrise</title><div id=\"app\">中文系列</div></html>";
        let markers = vec![
            ("title".to_owned(), "Summrise".to_owned()),
            ("zh".to_owned(), "中文系列".to_owned()),
            ("absent".to_owned(), "nope".to_owned()),
        ];
        let (present, missing) = evaluate_markers(&markers, body.as_bytes());
        assert_eq!(present["title"], json!(true));
        assert_eq!(present["zh"], json!(true));
        assert_eq!(present["absent"], json!(false));
        assert_eq!(missing, vec!["absent".to_owned()]);
    }

    #[test]
    fn byte_search_handles_multibyte_and_empty() {
        let hay = "接口: 中文".as_bytes();
        assert!(contains_bytes(hay, "中文".as_bytes()));
        assert!(contains_bytes(hay, "接口:".as_bytes()));
        assert!(!contains_bytes(hay, "以太网".as_bytes()));
        assert!(contains_bytes(hay, b""));
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_page_check_is_unsupported_after_marker_validation() {
        assert_eq!(
            check("http://127.0.0.1:18080/", &["k=v".into()], 100)
                .unwrap_err()
                .code,
            "unsupported_platform"
        );
        assert_eq!(
            check("http://127.0.0.1:18080/", &["bad".into()], 100)
                .unwrap_err()
                .exit,
            2
        );
    }
}
