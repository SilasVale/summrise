//! Scrub every browse string that can reach a client.
//!
//! Page text, URLs, CDP errors and the health `last_error` are all attacker-influenced: a page can
//! put a boot token, an `srm_…` capability or an `Authorization` header into a title, an exception
//! message or a redirect target. The scrub here is deliberately shape-based (plus the registered
//! per-boot token), never key-name-based: a single free-form string has no keys to rely on.

use std::sync::{Mutex, OnceLock};

use serde_json::Value;

pub const REDACTED: &str = "[redacted]";

static SECRETS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

fn secrets() -> &'static Mutex<Vec<String>> {
    SECRETS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Register the per-boot token (or any other runtime secret) before serving requests.
///
/// Short strings are ignored on purpose: a one-character "secret" would redact most of a page.
pub fn register_secret(secret: &str) {
    if secret.len() < 8 {
        return;
    }
    let mut held = secrets()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !held.iter().any(|known| known == secret) {
        held.push(secret.to_owned());
    }
}

fn known_secrets() -> Vec<String> {
    let mut held = secrets()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    held.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    held.clone()
}

/// Scrub with the registered runtime secrets. This is the form every wire response uses.
pub fn scrub(input: &str) -> String {
    let secrets = known_secrets();
    scrub_with(input, &secrets)
}

/// Scrub a JSON tree in place (by value), so `last_error` and page payloads cannot smuggle a
/// secret through a nested field.
pub fn scrub_value(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(scrub(text)),
        Value::Array(items) => Value::Array(items.iter().map(scrub_value).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, child)| (key.clone(), scrub_value(child)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The pure form, so tests can inject a deterministic secret without touching global state.
pub fn scrub_with(input: &str, secrets: &[String]) -> String {
    let mut out = input.to_owned();
    for secret in secrets {
        if !secret.is_empty() {
            out = out.replace(secret, REDACTED);
        }
    }
    for name in ["srm_", "sk-", "ghp_", "xoxb-"] {
        out = scrub_prefixed(&out, name);
    }
    for name in ["x-summrise-browse", "authorization", "token", "password"] {
        out = scrub_named_value(&out, name);
    }
    out
}

/// Replace a known secret prefix followed by credential-shaped characters.
fn scrub_prefixed(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    loop {
        let Some(position) = find_ci(rest, prefix) else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..position]);
        let after = &rest[position + prefix.len()..];
        let take = after
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_' || *byte == b'-')
            .count();
        if take == 0 {
            out.push_str(&rest[position..position + prefix.len()]);
            rest = after;
        } else {
            out.push_str(REDACTED);
            rest = &after[take..];
        }
    }
}

/// Remove the value of `name: value` / `name=value`, keeping the key so a reader can see what was
/// hidden. `Authorization: Bearer <token>` hides the bearer token and the scheme together.
fn scrub_named_value(input: &str, name: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    loop {
        let Some(position) = find_ci(rest, name) else {
            out.push_str(rest);
            return out;
        };
        let tail = &rest[position + name.len()..];
        let separator = tail.find([':', '=']);
        let Some(separator) = separator.filter(|at| *at <= 4) else {
            out.push_str(&rest[..position + name.len()]);
            rest = tail;
            continue;
        };
        let after_separator = &tail[separator + 1..];
        let whitespace = after_separator
            .bytes()
            .take_while(|byte| byte.is_ascii_whitespace())
            .count();
        let value_start = position + name.len() + separator + 1 + whitespace;
        let mut value = &rest[value_start..];
        let bearer = value
            .get(..7)
            .is_some_and(|word| word.eq_ignore_ascii_case("bearer "));
        if bearer {
            value = &value[7..];
        }
        let value_len = value
            .bytes()
            .take_while(|byte| {
                !byte.is_ascii_whitespace() && !matches!(byte, b',' | b';' | b'"' | b'\'' | b'}')
            })
            .count();
        if value_len == 0 {
            out.push_str(&rest[..value_start]);
            rest = &rest[value_start..];
            continue;
        }
        out.push_str(&rest[..value_start]);
        out.push_str(REDACTED);
        rest = &rest[value_start + value_len..];
    }
}

fn find_ci(haystack: &str, needle: &str) -> Option<usize> {
    let lower = haystack.to_ascii_lowercase();
    lower.find(&needle.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn browse_redaction_hides_shaped_secrets_and_header_values() {
        let secrets = vec!["s3cret-boot-token".to_owned()];
        let raw = "open srm_AbC123 x-summrise-browse: s3cret-boot-token Authorization: Bearer srm_xyz789 token=hunter2 skip srm_ plain";
        let clean = scrub_with(raw, &secrets);
        assert!(!clean.contains("s3cret-boot-token"));
        assert!(!clean.contains("srm_AbC123"));
        assert!(!clean.contains("srm_xyz789"));
        assert!(!clean.contains("hunter2"));
        assert!(clean.contains("x-summrise-browse"));
        assert!(clean.contains("Authorization"));
        assert!(clean.contains("skip srm_ plain"));
    }

    #[test]
    fn browse_redaction_walks_nested_json_and_keeps_plain_values() {
        let value = json!({
            "error": {"message": "CDP failed: srm_deadbeef and Authorization: Bearer sk-1234"},
            "nodes": [{"name": "srm_cafe", "role": "button"}],
            "count": 2,
        });
        let clean = scrub_value(&value);
        let wire = clean.to_string();
        assert!(!wire.contains("srm_deadbeef"));
        assert!(!wire.contains("sk-1234"));
        assert!(!wire.contains("srm_cafe"));
        assert_eq!(clean["count"], 2);
        assert_eq!(clean["nodes"][0]["role"], "button");
    }

    #[test]
    fn browse_registered_secret_is_used_by_the_wire_scrubber() {
        register_secret("wire-token-0123456789");
        assert!(!scrub("url?token=wire-token-0123456789").contains("wire-token-0123456789"));
    }
}
