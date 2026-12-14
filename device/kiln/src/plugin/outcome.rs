//! What a tool call reports back: the structured payload, its error flag and the redacted message.

use serde_json::{json, Value};

use super::{redact, Executor};

/// A tool outcome: the structured MCP result payload and an error flag.
#[derive(Debug)]
pub struct ToolOutcome {
    pub payload: Value,
    pub is_error: bool,
}

impl ToolOutcome {
    pub(super) fn ok(payload: Value) -> Self {
        Self {
            payload,
            is_error: false,
        }
    }

    pub(super) fn fail(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            payload: json!({"code": code.into(), "message": message.into()}),
            is_error: true,
        }
    }
}

pub(super) fn safe_message(message: &str, executor: &impl Executor) -> String {
    let secrets = executor.secrets();
    let value = redact(
        &Value::String(message.chars().take(256).collect()),
        &secrets,
    );
    value.as_str().unwrap_or("the call failed").to_owned()
}
