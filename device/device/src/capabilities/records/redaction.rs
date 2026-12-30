//! Conservative server-side redaction for operation records.
//!
//! The tool text tells the AI not to write tokens, passwords, private keys, cookies or
//! `Authorization` values. That is guidance, not a guarantee, so every string field is scanned
//! before it is stored and credential-shaped spans are replaced with `[已脱敏]`; a record that
//! changed is marked `redacted:true` so the page can say "redacted, check the steps still read
//! correctly". The scan is deliberately conservative: known token prefixes, `Bearer <token>`,
//! PEM private-key blocks and `name=value` / `name: value` assignments whose name is
//! credential-like. It is not a secret detector and must never be presented as one.
//!
//! Only the change flag matters to the caller; the redacted text is what lands on disk, in the
//! in-memory index and in the record hash for key idempotency.

use serde_json::Value;

use super::wire::{Content, Repro, ReproAction};

/// The replacement text. The page looks for the record's `redacted` flag; the marker is what a
/// reader sees inside a field.
pub const MARKER: &str = "[已脱敏]";

/// The credential-like names whose assigned value is always replaced.
const CREDENTIAL_NAMES: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "passphrase",
    "token",
    "access_token",
    "refresh_token",
    "id_token",
    "secret",
    "client_secret",
    "api_key",
    "apikey",
    "api-key",
    "access_key",
    "secret_key",
    "private_key",
    "authorization",
    "auth",
    "credential",
    "credentials",
    "cookie",
    "set-cookie",
    "session",
    "session_id",
];

/// The token prefixes replaced wherever they appear (the whole token-shaped run, at least 8
/// trailing characters, so a short word is not clobbered).
const TOKEN_PREFIXES: &[&str] = &[
    "sk-",
    "ghp_",
    "gho_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "srm_",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxr-",
    "akia",
];

/// Redact every string field of `content` in place; `true` when anything changed.
pub fn redact_content(content: &mut Content) -> bool {
    let mut changed = false;
    changed |= redact_field(&mut content.title);
    changed |= redact_field(&mut content.scenario);
    for step in &mut content.steps {
        changed |= redact_field(step);
    }
    changed |= redact_field(&mut content.verification);
    changed |= redact_field(&mut content.notes);
    for tag in &mut content.tags {
        changed |= redact_field(tag);
    }
    if let Some(repro) = &mut content.repro {
        changed |= redact_repro(repro);
    }
    changed
}

fn redact_repro(repro: &mut Repro) -> bool {
    let mut changed = redact_field(&mut repro.workspace_root);
    for action in &mut repro.actions {
        changed |= redact_action(action);
    }
    changed
}

fn redact_action(action: &mut ReproAction) -> bool {
    let mut changed = false;
    for value in action.arguments.values_mut() {
        changed |= redact_value(value);
    }
    if let Some(expect) = &mut action.expect {
        if let Some(pattern) = &mut expect.output_matches {
            changed |= redact_field(pattern);
        }
        if let Some(pattern) = &mut expect.output_not_matches {
            changed |= redact_field(pattern);
        }
    }
    changed
}

/// Redact every string leaf in a JSON value (object keys are never changed).
pub fn redact_value(value: &mut Value) -> bool {
    match value {
        Value::String(text) => redact_field(text),
        Value::Array(items) => {
            let mut changed = false;
            for item in items {
                changed |= redact_value(item);
            }
            changed
        }
        Value::Object(map) => {
            let mut changed = false;
            for item in map.values_mut() {
                changed |= redact_value(item);
            }
            changed
        }
        _ => false,
    }
}

/// Redact one string field; `true` when it changed.
pub fn redact_field(text: &mut String) -> bool {
    let mut changed = false;
    let mut current = std::mem::take(text);
    for pass in [
        redact_private_keys,
        redact_bearer,
        redact_token_shapes,
        redact_assignments,
    ] {
        let (next, pass_changed) = pass(&current);
        current = next;
        changed |= pass_changed;
    }
    *text = current;
    changed
}

/// Replace `[start, end)` byte ranges (sorted, non-overlapping) with `MARKER`.
fn replace_spans(text: &str, spans: &[(usize, usize)]) -> String {
    if spans.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for &(start, end) in spans {
        if start < cursor || end > text.len() || start > end {
            continue;
        }
        out.push_str(&text[cursor..start]);
        out.push_str(MARKER);
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

fn find_ci(haystack: &str, needle_lower: &str, from: usize) -> Option<usize> {
    if from > haystack.len() || !haystack.is_char_boundary(from) {
        return None;
    }
    let rest = &haystack[from..];
    let lower = rest.to_lowercase();
    // Lowercasing can change byte lengths for some Unicode characters; fall back to scanning
    // ASCII-case-insensitively on byte boundaries when lengths differ.
    if lower.len() != rest.len() {
        return find_ascii_ci(rest, needle_lower).map(|offset| from + offset);
    }
    lower.find(needle_lower).map(|offset| from + offset)
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let hay = haystack.as_bytes();
    let needle = needle.as_bytes();
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).find(|&i| {
        hay[i..i + needle.len()]
            .iter()
            .zip(needle)
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
    })
}

fn redact_private_keys(text: &str) -> (String, bool) {
    let mut spans = Vec::new();
    let mut from = 0usize;
    while let Some(begin) = find_ci(text, "-----begin", from) {
        // Only a PEM private-key header counts (`-----BEGIN ... PRIVATE KEY-----`).
        let Some(header_end_rel) = text[begin + 5..].find("-----") else {
            break;
        };
        let header_end = begin + 5 + header_end_rel + 5;
        let header = &text[begin..header_end];
        if !header.to_ascii_uppercase().contains("PRIVATE KEY") {
            from = header_end.max(begin + 5);
            continue;
        }
        // Find the matching END marker after the header; otherwise redact through end of text.
        let end = match find_ci(text, "-----end", header_end) {
            Some(end_begin) => match text[end_begin..].find("-----") {
                Some(rel) => {
                    let marker_end = end_begin + rel + 5;
                    // The END line's trailing newline is not part of the key block.
                    marker_end
                }
                None => text.len(),
            },
            None => text.len(),
        };
        spans.push((begin, end));
        from = end;
        if from >= text.len() {
            break;
        }
    }
    if spans.is_empty() {
        (text.to_owned(), false)
    } else {
        (replace_spans(text, &spans), true)
    }
}

fn token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+' | b'/' | b'=')
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-')
}

fn redact_bearer(text: &str) -> (String, bool) {
    let mut spans = Vec::new();
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find("bearer") {
        let start = from + rel;
        let before_ok = start == 0 || !word_char(bytes[start - 1] as char);
        let after = start + "bearer".len();
        if !before_ok {
            from = after;
            continue;
        }
        // Skip spaces/tabs after the keyword.
        let mut cursor = after;
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
            cursor += 1;
        }
        if cursor == after {
            from = after;
            continue;
        }
        let value_start = cursor;
        if bytes.get(cursor).is_some_and(|b| *b == b'"' || *b == b'\'') {
            cursor += 1;
            let quote = bytes[cursor - 1];
            let inner_start = cursor;
            while cursor < bytes.len() && bytes[cursor] != quote {
                cursor += 1;
            }
            if cursor > inner_start {
                spans.push((inner_start, cursor));
            }
            if cursor < bytes.len() {
                cursor += 1;
            }
        } else {
            while cursor < bytes.len()
                && !bytes[cursor].is_ascii_whitespace()
                && bytes[cursor] != b'"'
                && bytes[cursor] != b'\''
                && bytes[cursor] != b','
                && bytes[cursor] != b';'
            {
                cursor += 1;
            }
            if cursor > value_start {
                spans.push((value_start, cursor));
            }
        }
        from = cursor.max(after);
    }
    if spans.is_empty() {
        (text.to_owned(), false)
    } else {
        (replace_spans(text, &spans), true)
    }
}

fn redact_token_shapes(text: &str) -> (String, bool) {
    let bytes = text.as_bytes();
    let lower = text.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let at_boundary = i == 0 || {
            let prev = bytes[i - 1];
            !(prev.is_ascii_alphanumeric() || prev == b'_')
        };
        if at_boundary {
            let mut hit: Option<usize> = None;
            for prefix in TOKEN_PREFIXES {
                if lower_bytes[i..].starts_with(prefix.as_bytes()) {
                    hit = Some(prefix.len());
                    break;
                }
            }
            if let Some(prefix_len) = hit {
                let mut end = i + prefix_len;
                while end < bytes.len() && token_char(bytes[end]) {
                    end += 1;
                }
                if end - (i + prefix_len) >= 6 {
                    spans.push((i, end));
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    if spans.is_empty() {
        (text.to_owned(), false)
    } else {
        (replace_spans(text, &spans), true)
    }
}

fn redact_assignments(text: &str) -> (String, bool) {
    let bytes = text.as_bytes();
    let lower = text.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let before_ok = i == 0 || {
            let prev = bytes[i - 1];
            !(prev.is_ascii_alphanumeric() || prev == b'_' || prev == b'-')
        };
        if before_ok {
            let mut matched: Option<(usize, &str)> = None;
            for name in CREDENTIAL_NAMES {
                if lower_bytes[i..].starts_with(name.as_bytes()) {
                    let after = i + name.len();
                    let after_ok = after >= bytes.len() || {
                        let next = bytes[after];
                        !(next.is_ascii_alphanumeric() || next == b'_' || next == b'-')
                    };
                    if after_ok {
                        matched = Some((after, name));
                        break;
                    }
                }
            }
            if let Some((name_end, _)) = matched {
                let mut cursor = name_end;
                // Optional closing quote of a JSON-style key (`"password": "..."`).
                if cursor < bytes.len() && (bytes[cursor] == b'"' || bytes[cursor] == b'\'') {
                    cursor += 1;
                }
                while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t') {
                    cursor += 1;
                }
                if cursor < bytes.len() && (bytes[cursor] == b'=' || bytes[cursor] == b':') {
                    cursor += 1;
                    while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\t')
                    {
                        cursor += 1;
                    }
                    let value_start = cursor;
                    if cursor < bytes.len() && (bytes[cursor] == b'"' || bytes[cursor] == b'\'') {
                        let quote = bytes[cursor];
                        cursor += 1;
                        let inner_start = cursor;
                        while cursor < bytes.len() && bytes[cursor] != quote {
                            cursor += 1;
                        }
                        if cursor > inner_start {
                            spans.push((inner_start, cursor));
                        }
                        if cursor < bytes.len() {
                            cursor += 1;
                        }
                    } else {
                        while cursor < bytes.len()
                            && !bytes[cursor].is_ascii_whitespace()
                            && !matches!(
                                bytes[cursor],
                                b',' | b';' | b'&' | b')' | b']' | b'}' | b'"' | b'\''
                            )
                        {
                            cursor += 1;
                        }
                        if cursor > value_start {
                            spans.push((value_start, cursor));
                        }
                    }
                    i = cursor.max(i + 1);
                    continue;
                }
            }
        }
        i += 1;
    }
    if spans.is_empty() {
        (text.to_owned(), false)
    } else {
        (replace_spans(text, &spans), true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redact(text: &str) -> (String, bool) {
        let mut owned = text.to_owned();
        let changed = redact_field(&mut owned);
        (owned, changed)
    }

    #[test]
    fn bearer_and_token_shapes_are_replaced() {
        let (out, changed) = redact("curl -H 'Authorization: Bearer abc.def.ghi' https://x");
        assert!(changed);
        assert!(out.contains(MARKER));
        assert!(!out.contains("abc.def.ghi"));
        assert!(
            !out.contains("Bearer"),
            "the bearer credential shape is gone: {out}"
        );

        for (input, leaked) in [
            ("token sk-1234567890abcdef", "sk-1234567890abcdef"),
            ("use ghp_abcdefghijklmnopqrstuvwxyz0123456789", "ghp_"),
            ("srm_abcdefghijklmnop", "srm_abcdefghijklmnop"),
            ("xoxb-1234567890-abcdef", "xoxb-"),
        ] {
            let (out, changed) = redact(input);
            assert!(changed, "{input}");
            assert!(!out.contains(leaked), "{input} -> {out}");
            assert!(out.contains(MARKER), "{input} -> {out}");
        }
    }

    #[test]
    fn assignments_and_json_fields_are_replaced() {
        for (input, leaked) in [
            ("password=hunter2 user=me", "hunter2"),
            ("PASSWORD: s3cret", "s3cret"),
            ("{\"api_key\": \"abcd1234\"}", "abcd1234"),
            ("export TOKEN=abcdef123456", "abcdef123456"),
            ("Cookie: sessionid=abc123; theme=dark", "abc123"),
        ] {
            let (out, changed) = redact(input);
            assert!(changed, "{input}");
            assert!(!out.contains(leaked), "{input} -> {out}");
        }
    }

    #[test]
    fn private_key_blocks_are_replaced_whole() {
        let text = "before\n-----BEGIN RSA PRIVATE KEY-----\nMIIEow\nabc\n-----END RSA PRIVATE KEY-----\nafter";
        let (out, changed) = redact(text);
        assert!(changed);
        assert!(!out.contains("MIIEow"));
        assert!(out.contains("before"));
        assert!(out.contains("after"));
    }

    #[test]
    fn ordinary_text_is_left_alone() {
        for text in [
            "run scripts/check.sh --fast and read the exit code",
            "the token is required by the tool; explain it",
            "check the password prompt appears",
            "scenario: publish step notes",
        ] {
            let (out, changed) = redact(text);
            assert!(!changed, "{text} -> {out}");
            assert_eq!(out, text);
        }
    }

    #[test]
    fn nested_repro_arguments_are_redacted() {
        let mut content = Content {
            title: "t".into(),
            scenario: "s".into(),
            steps: vec!["step".into()],
            verification: String::new(),
            notes: String::new(),
            tags: vec!["tag".into()],
            repro: Some(Repro {
                workspace_root: "workspace".into(),
                actions: vec![ReproAction {
                    tool: "runs.exec".into(),
                    arguments: serde_json::Map::from_iter([(
                        "command".into(),
                        serde_json::json!("curl -H 'Authorization: Bearer topsecret123'"),
                    )]),
                    expect: None,
                }],
            }),
        };
        assert!(redact_content(&mut content));
        let command = content.repro.as_ref().unwrap().actions[0].arguments["command"]
            .as_str()
            .unwrap();
        assert!(!command.contains("topsecret123"), "{command}");
        assert!(command.contains(MARKER), "{command}");
    }
}
