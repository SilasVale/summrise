//! The shared redaction vocabulary: credential shapes, configured values and JSON keys.

use super::{LogPage, MAX_LINE_BYTES};

/// Credential-shaped prefixes, longest first so a broader prefix is tried before
/// a shorter one it contains. Shared by the CLI log and MCP payload redactors;
/// matching is literal (`starts_with`), never a regex.
pub const SECRET_PREFIXES: &[&str] = &[
    "authorization:",
    "credential=",
    "password=",
    "api_key=",
    "passwd=",
    "secret=",
    "apikey=",
    "token=",
    "home=",
    "root=",
    "path=",
    "key=",
    "dir=",
];

/// The one shared pattern redactor used by the CLI log boundary (`redact_page`
/// via `redact`) and by the MCP payload/key boundary (`redact_value_or_key`).
/// Configured secret values are applied separately by `redact_values`, longest
/// match first. `bare_tokens` is off only for MCP string values, where an opaque
/// 33-character job id is a legitimate identifier rather than a credential.
/// The input is never echoed in a refusal sentence.
pub fn redact_secret_shapes(text: &str, bare_tokens: bool) -> String {
    let text = redact_private_key(text);
    let text = redact_authorization(&text);
    let text = redact_assignments(&text);
    if bare_tokens {
        redact_bare_tokens(&text)
    } else {
        text
    }
}

/// Redacts one bounded log line before it is written or returned.
pub(crate) fn redact(line: &[u8]) -> String {
    let truncated = if line.len() > MAX_LINE_BYTES {
        &line[..MAX_LINE_BYTES]
    } else {
        line
    };
    let text = String::from_utf8_lossy(truncated).replace('\n', "");
    redact_secret_shapes(&text, true)
}

/// Replaces configured secret values literally, before the pattern chain runs.
/// Values of at least four bytes are matched anywhere in the line; shorter
/// values must be a whole whitespace-delimited token so a value like `"a"`
/// cannot eat every `a` in a log. Longest values are applied first so a short
/// secret cannot shadow a longer one.
pub fn redact_values(text: &str, values: &[String]) -> String {
    let mut ordered: Vec<&String> = values
        .iter()
        .filter(|value| !value.is_empty() && value.as_str() != "[REDACTED]")
        .collect();
    // `sort_by_key` is stable, so equal-length secrets keep their input order.
    ordered.sort_by_key(|value| std::cmp::Reverse(value.len()));
    let mut output = text.to_owned();
    for value in ordered {
        // A whitespace-bearing value can never be a single whitespace-delimited
        // token, so match it literally even when it is only 1-3 bytes long.
        if value.len() >= 4 || value.chars().any(char::is_whitespace) {
            output = output.replace(value.as_str(), "[REDACTED]");
        } else {
            output = replace_exact_tokens(&output, value.as_str());
        }
    }
    output
}

fn replace_exact_tokens(text: &str, value: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find(value) {
        let end = index + value.len();
        let starts_token = index == 0
            || rest[..index]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        let ends_token =
            end == rest.len() || rest[end..].chars().next().is_some_and(char::is_whitespace);
        if starts_token && ends_token {
            output.push_str(&rest[..index]);
            output.push_str("[REDACTED]");
        } else {
            output.push_str(&rest[..end]);
        }
        rest = &rest[end..];
    }
    output.push_str(rest);
    output
}

/// Applies the value-aware layer first, then the ordinary pattern redactor so
/// token/PEM/assignment rules still fire on the remaining text.
pub(crate) fn redact_page(page: &mut LogPage, values: &[String]) {
    for row in &mut page.rows {
        let valued = redact_values(row, values);
        *row = redact(valued.as_bytes());
    }
}

/// Redacts one untrusted string that reaches MCP as a JSON object key or a bare
/// value. Configured secrets are substituted literally, longest match first,
/// then the shared shape rules run, then a whole-string test collapses anything
/// that is itself credential-shaped to `[REDACTED]` (a `token=`/`key=`/`secret=`/
/// `password=` prefix or a secret-key word). Over-redaction is preferred to
/// leaking a secret; the original text never appears in a refusal sentence.
pub fn redact_value_or_key(text: &str, values: &[String], bare_tokens: bool) -> String {
    let valued = redact_values(text, values);
    let shaped = redact_secret_shapes(&valued, bare_tokens);
    let lowered = shaped.to_ascii_lowercase();
    if is_secret_key(&shaped)
        || SECRET_PREFIXES
            .iter()
            .any(|prefix| lowered.starts_with(prefix))
    {
        return "[REDACTED]".to_owned();
    }
    shaped
}

/// Recursive string redactor for a JSON envelope at the CLI boundary. Numeric
/// and boolean fields (cursors, flags) are untouched by design.
pub fn redact_json_value(value: &mut serde_json::Value, values: &[String]) {
    match value {
        serde_json::Value::String(text) => *text = redact_values(text, values),
        serde_json::Value::Array(items) => {
            for item in items {
                redact_json_value(item, values);
            }
        }
        serde_json::Value::Object(fields) => {
            for field in fields.values_mut() {
                redact_json_value(field, values);
            }
        }
        _ => {}
    }
}

/// Replaces standalone credential-shaped tokens: long opaque runs of URL-safe
/// characters that carry both letters and digits. Short words and ordinary
/// JSON text are left alone; over-redaction is preferred to leaking a token.
pub fn redact_bare_tokens(text: &str) -> String {
    const MIN_TOKEN: usize = 32;
    let mut output = String::with_capacity(text.len());
    let mut pending = String::new();
    for character in text.chars() {
        let token_char = character.is_ascii_alphanumeric() || character == '_' || character == '-';
        if token_char {
            pending.push(character);
            continue;
        }
        flush_token(&mut output, &mut pending, MIN_TOKEN);
        output.push(character);
    }
    flush_token(&mut output, &mut pending, MIN_TOKEN);
    output
}

fn flush_token(output: &mut String, pending: &mut String, minimum: usize) {
    if pending.is_empty() {
        return;
    }
    let letters = pending.bytes().any(|byte| byte.is_ascii_alphabetic());
    let digits = pending.bytes().any(|byte| byte.is_ascii_digit());
    if pending.len() >= minimum && letters && digits {
        output.push_str("[REDACTED]");
    } else {
        output.push_str(pending);
    }
    pending.clear();
}

fn redact_private_key(text: &str) -> String {
    let marker = "-----BEGIN ";
    let Some(start) = text.find(marker) else {
        return text.to_owned();
    };
    let tail = &text[start + marker.len()..];
    let Some(end) = tail.find("-----") else {
        return format!("{}[REDACTED]", &text[..start]);
    };
    let label = &tail[..end];
    if !(label.contains("PRIVATE KEY") || label.contains("KEY")) {
        return text.to_owned();
    }
    let after = &tail[end + 5..];
    let close = format!("-----END {label}-----");
    let remainder = after
        .find(&close)
        .map(|index| &after[index + close.len()..])
        .unwrap_or("");
    format!("{}[REDACTED]{}", &text[..start], remainder)
}

fn redact_authorization(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let Some(index) = lower.find("authorization:") else {
        return text.to_owned();
    };
    let after = &text[index + "authorization:".len()..];
    let trimmed = after.trim_start();
    if !trimmed.to_ascii_lowercase().starts_with("bearer ") {
        return text.to_owned();
    }
    let consumed = after.len() - trimmed.len() + "bearer ".len();
    let rest = &after[consumed..];
    let token_len = rest
        .find(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .unwrap_or(rest.len());
    format!(
        "{}Authorization: Bearer [REDACTED]{}",
        &text[..index],
        &rest[token_len..]
    )
}

pub fn redact_assignments(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(equal) = rest.find('=') {
        let key_start = rest[..equal]
            .rfind(|c: char| c.is_whitespace() || c == ',' || c == ';')
            .map(|index| index + 1)
            .unwrap_or(0);
        let key = &rest[key_start..equal];
        output.push_str(&rest[..key_start]);
        if is_secret_key(key) {
            output.push_str(key);
            output.push_str("=[REDACTED]");
        } else {
            output.push_str(key);
            output.push('=');
        }
        let after = &rest[equal + 1..];
        let value_end = after
            .find(|c: char| c.is_whitespace() || c == ',' || c == ';')
            .unwrap_or(after.len());
        if !is_secret_key(key) {
            output.push_str(&after[..value_end]);
        }
        rest = &after[value_end..];
    }
    output.push_str(rest);
    output
}

pub fn is_secret_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    ["PASSWORD", "SECRET", "TOKEN", "KEY"]
        .iter()
        .any(|word| upper.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_values_replaces_short_secret_everywhere() {
        let values = vec!["s3cr3t".to_owned()];
        assert_eq!(
            redact_values("use s3cr3t with s3cr3t", &values),
            "use [REDACTED] with [REDACTED]"
        );
    }
    #[test]
    fn redact_values_short_value_only_replaces_whole_token() {
        let values = vec!["a".to_owned()];
        assert_eq!(
            redact_values("a banana a ab a", &values),
            "[REDACTED] banana [REDACTED] ab [REDACTED]"
        );
    }
    #[test]
    fn redact_values_uses_longest_match_first() {
        let values = vec!["s3cr3t".to_owned(), "s3cr3tttt".to_owned()];
        assert_eq!(redact_values("s3cr3tttt", &values), "[REDACTED]");
    }
    /// A short configured secret must not shadow a longer one that contains
    /// it: the longest configured value is applied first, and reversing the
    /// caller's order cannot change the result. Pure string logic, no I/O and
    /// no platform-dependent helper.
    #[test]
    fn redact_values_longest_match_first_is_input_order_independent() {
        let mut values = vec!["s3cr3t".to_owned(), "s3cr3t-long-secret".to_owned()];
        let text = "xs3cr3t-long-secrety";
        assert_eq!(redact_values(text, &values), "x[REDACTED]y");
        values.reverse();
        assert_eq!(redact_values(text, &values), "x[REDACTED]y");
    }
    #[test]
    fn redact_values_skips_empty_and_marker_values() {
        let values = vec![String::new(), "[REDACTED]".to_owned()];
        assert_eq!(redact_values("plain text", &values), "plain text");
    }
    #[test]
    fn redact_values_matches_value_containing_whitespace() {
        let values = vec!["sh ort".to_owned()];
        assert_eq!(
            redact_values("key sh ort end", &values),
            "key [REDACTED] end"
        );
    }
    #[test]
    fn redact_values_short_whitespace_value_is_matched_as_substring() {
        let values = vec!["a b".to_owned()];
        assert_eq!(
            redact_values("x a b y a b", &values),
            "x [REDACTED] y [REDACTED]"
        );
    }
    #[test]
    fn redact_page_applies_values_then_pattern_rules_and_keeps_metadata() {
        let values = vec!["s3cr3t".to_owned()];
        let long_token = "abcdefghij0123456789abcdefghij0123456789";
        let mut page = LogPage {
            rows: vec![format!("s3cr3t {long_token}")],
            next_cursor: 99,
            truncated: true,
            cap_reached: true,
        };
        redact_page(&mut page, &values);
        assert_eq!(page.rows, vec!["[REDACTED] [REDACTED]"]);
        assert_eq!(page.next_cursor, 99);
        assert!(page.truncated);
        assert!(page.cap_reached);
    }
}
