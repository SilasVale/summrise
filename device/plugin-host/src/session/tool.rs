//! The session's tool helpers, split out of `session.rs`.
//!
//! [`parse_tool`] turns one `tools/list` entry into a [`PluginTool`] and [`text_of`] flattens a
//! `tools/call` result to its text. The session types themselves live in `wire`.

use serde_json::{json, Value};

use super::wire::{PluginTool, SessionError};

pub(super) fn text_of(result: &Value) -> String {
    let Some(content) = result.get("content").and_then(Value::as_array) else {
        return result.to_string();
    };
    let mut texts = Vec::new();
    for block in content {
        match block.get("text").and_then(Value::as_str) {
            Some(text) => texts.push(text.to_owned()),
            None => return result.to_string(),
        }
    }
    texts.join("\n")
}

/// Parse one entry of `tools/list`.
pub(super) fn parse_tool(tool: &Value) -> Result<PluginTool, SessionError> {
    let name = tool
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| SessionError::Protocol("a plugin tool has no name".to_owned()))?
        .to_owned();
    let input_schema = tool
        .get("inputSchema")
        .cloned()
        .unwrap_or_else(|| json!({ "type": "object" }));
    if !input_schema.is_object() {
        return Err(SessionError::Protocol(format!(
            "tool {name} has a non-object inputSchema"
        )));
    }
    let annotations = tool.get("annotations");
    let hint = |key: &str| {
        annotations
            .and_then(|annotations| annotations.get(key))
            .and_then(Value::as_bool)
    };
    Ok(PluginTool {
        name,
        title: tool.get("title").and_then(Value::as_str).map(str::to_owned),
        description: tool
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_owned),
        input_schema,
        read_only: hint("readOnlyHint"),
        destructive: hint("destructiveHint"),
        idempotent: hint("idempotentHint"),
        open_world: hint("openWorldHint"),
    })
}
