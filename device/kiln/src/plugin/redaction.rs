//! Bounded, prefix-aware redaction of everything an MCP client may see.
//!
//! Every untrusted string is truncated and every secret is replaced by its prefix before a value
//! leaves the plugin: an endpoint, a call token, or anything the executor names.

use serde_json::Value;

use summrise_kiln::logs::{redact_value_or_key, SECRET_PREFIXES};

/// Maximum characters retained from any single untrusted string.
const MAX_TEXT_CHARS: usize = 2048;

fn redact_word(word: &str, secrets: &[String], pending: &mut bool) -> Option<String> {
    if *pending {
        // An Authorization/Bearer header may carry the credential in the next
        // several words; over-redaction is safer than leaking a token.
        return Some("[REDACTED]".to_owned());
    }
    let mut safe = word.to_owned();
    for secret in secrets {
        if !secret.is_empty() && safe.contains(secret.as_str()) {
            safe = safe.replace(secret.as_str(), "[REDACTED]");
        }
    }
    let lowered = safe.to_ascii_lowercase();
    if lowered == "bearer" || lowered == "authorization" || lowered.starts_with("authorization:") {
        *pending = true;
        return Some("[REDACTED]".to_owned());
    }
    if lowered.contains("-----begin") || lowered.contains("private key") {
        return Some("[REDACTED]".to_owned());
    }
    if SECRET_PREFIXES
        .iter()
        .any(|prefix| lowered.starts_with(prefix))
    {
        return Some("[REDACTED]".to_owned());
    }
    // Any host path, absolute or drive-qualified, is removed from MCP output.
    if safe.starts_with('/') || safe.starts_with("\\\\") || safe.contains("/home/") {
        return Some("[REDACTED]".to_owned());
    }
    if safe.len() > 2 && safe.as_bytes()[1] == b':' {
        return Some("[REDACTED]".to_owned());
    }
    if safe.chars().count() > MAX_TEXT_CHARS {
        return None;
    }
    Some(safe)
}

/// Shared redaction for all untrusted text reaching an MCP result. Every
/// string in `value` — including preflight messages, drift summaries and job
/// summaries — passes through this helper before serialization.
pub fn redact(value: &Value, secrets: &[String]) -> Value {
    match value {
        Value::String(text) => {
            // Values use the shared key/value redactor too. Bare-token collapse
            // is disabled only here: the opaque 33-character job id is a
            // legitimate identifier, not a credential. Object *keys* use it.
            let text = redact_value_or_key(text, secrets, false);
            let collapsed = if text.contains("-----BEGIN") || text.contains("PRIVATE KEY") {
                "[REDACTED]".to_owned()
            } else {
                text
            };
            let mut pending = false;
            let mut words: Vec<String> = Vec::new();
            for word in collapsed.split_whitespace() {
                if let Some(safe) = redact_word(word, secrets, &mut pending) {
                    words.push(safe);
                } else {
                    words.push("[REDACTED]".to_owned());
                }
            }
            let mut joined = words.join(" ");
            if joined.chars().count() > MAX_TEXT_CHARS {
                joined = joined.chars().take(MAX_TEXT_CHARS).collect();
                joined.push_str(" ...[REDACTED]");
            }
            Value::String(joined)
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| redact(item, secrets)).collect())
        }
        Value::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, item)| {
                    (
                        redact_value_or_key(key, secrets, true),
                        redact(item, secrets),
                    )
                })
                .collect(),
        ),
        other => other.clone(),
    }
}
