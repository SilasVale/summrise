//! Argument preflight for one call: JSON-schema validation and the semantic rules that must
//! refuse before an auto task exists (split out of `call.rs` so the call path stays under the
//! monolith cap; behavior unchanged).

use serde_json::{Map, Value};
use summrise_core::{registry, WORKING_TXN_ARG};

use super::ToolError;

/// A bounded, printable rendering of an argument field name for a `-32602` sentence; the value
/// is never echoed and the name is capped so a malformed argument cannot smuggle a payload.
fn bounded_arg_field(name: &str) -> String {
    let mut shown = String::new();
    for character in name.chars() {
        if shown.len() >= 40 {
            shown.push_str("...");
            break;
        }
        if character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.') {
            shown.push(character);
        } else {
            shown.push('?');
        }
    }
    if shown.is_empty() {
        "<empty>".to_owned()
    } else {
        shown
    }
}

/// Render a numeric schema bound without a trailing `.0` for integral bounds.
fn display_bound(bound: f64) -> String {
    if bound.fract() == 0.0 && bound.abs() < 9.0e15 {
        format!("{}", bound as i64)
    } else {
        format!("{bound}")
    }
}

/// Validate a bare AI call's arguments against its declared tool schema before an auto task is
/// created. The schema is the same one `tools/list` advertises (a built-in registry tool's, or a
/// running plugin's advertised `inputSchema`), so a missing/mistyped/unknown argument is refused
/// `-32602` without creating a task. A plugin can still apply rules beyond its advertised schema
/// (unclassifiable here); those surface as a normal plugin refusal on dispatch.
pub(super) fn validate_tool_arguments(
    name: &str,
    arguments: &Map<String, Value>,
    plugins: &crate::plugins::host::PluginHost,
) -> Result<(), String> {
    let schema = if let Some(definition) = registry::tool(name) {
        super::registry::input_schema(definition)
    } else {
        match plugins.tools().into_iter().find(|tool| tool.name == name) {
            Some(view) => view.input_schema,
            None => return Ok(()),
        }
    };
    // The auto path only runs when no legacy transaction was named. A null `txn` was dropped at
    // call entry and the gate reads any explicit one before capabilities, so the schema view
    // never includes `txn` and omitting it is not a schema error.
    let mut cleaned = arguments.clone();
    cleaned.remove(WORKING_TXN_ARG);
    // `terminal.create.kind` has a capability-typed refusal for an unknown string (the tool-level
    // "not supported" answer, not a `-32602`); let the semantic preflight decide that case while
    // the rest of the schema still validates. Every other `kind` enum (monitor, forward, auth,
    // plugin schemas) stays an ordinary `-32602`.
    if name == "terminal.create"
        && cleaned
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| !matches!(kind, "pty" | "ssh" | "serial"))
    {
        cleaned.insert("kind".to_owned(), Value::String("pty".to_owned()));
    }
    let mut errors = Vec::new();
    check_schema(&schema, &Value::Object(cleaned), "arguments", &mut errors);
    if errors.is_empty() {
        return Ok(());
    }
    let message = errors.join("; ");
    // `journal.day`'s two bounds are the whole argument contract; its own refusal explains the
    // semantic role of a missing bound (the schema supplies the field check, this keeps the
    // capability's diagnostic sentence).
    if name == "journal.day" {
        if message.contains("missing field `day_start_ms`") {
            return Err(format!(
                "{name}: `day_start_ms` is the first moment of the range and is required"
            ));
        }
        if message.contains("missing field `day_end_ms`") {
            return Err(format!(
                "{name}: `day_end_ms` is the moment after the range and is required"
            ));
        }
    }
    Err(format!("{name}: {message}"))
}

/// A semantic argument failure the capability would otherwise have answered after dispatch.
#[derive(Debug)]
pub(super) enum SemanticFailure {
    /// Malformed arguments: `-32602`, exactly as a schema-invalid call.
    Arguments(String),
    /// A capacity-typed tool refusal whose rule is an argument value (e.g. an unsupported
    /// terminal kind): the legacy tool-level error result, not a protocol error.
    Refused(String),
}

/// Validate the targeted capability argument rules that JSON Schema cannot express, before an
/// auto task exists. These are the same rules the capability applies at dispatch for the tools
/// listed below (the terminal rules share their helper; journal.day and browser.type mirror
/// their parse/byte checks); this is not every built-in argument rule, so the defensive
/// post-dispatch rollback remains for an unmirrored `Arguments`. A bare call that fails one of
/// the rules listed here leaves no task, no task event, no attached session and no audit row
/// naming a task.
pub(super) fn validate_semantic_arguments(
    name: &str,
    arguments: &Map<String, Value>,
) -> Result<(), SemanticFailure> {
    match name {
        "terminal.create" | "terminal.goal" => {
            match crate::capabilities::terminal::validate_arguments(name, arguments) {
                Ok(()) => Ok(()),
                Err(ToolError::Arguments(message)) => Err(SemanticFailure::Arguments(message)),
                Err(ToolError::Refused(message)) => Err(SemanticFailure::Refused(message)),
                // Only `Arguments` and `Refused` can come from argument validation; anything
                // else would be a capability bug and is left to the capability itself.
                Err(_) => Ok(()),
            }
        }
        "journal.day" => {
            let start = arguments.get("day_start_ms").and_then(Value::as_u64);
            let end = arguments.get("day_end_ms").and_then(Value::as_u64);
            if let (Some(start), Some(end)) = (start, end) {
                if end <= start {
                    return Err(SemanticFailure::Arguments(format!(
                        "{name}: `day_end_ms` must be after `day_start_ms`: the range is half-open, \
                         [start, end)"
                    )));
                }
                if end - start > 26 * 60 * 60 * 1000 {
                    return Err(SemanticFailure::Arguments(format!(
                        "{name}: the range must be no more than 26 hours apart"
                    )));
                }
            }
            Ok(())
        }
        "browser.type" => {
            if let Some(text) = arguments.get("text").and_then(Value::as_str) {
                let cap = crate::capabilities::browser::TEXT_MAX_BYTES;
                if text.len() > cap {
                    return Err(SemanticFailure::Arguments(format!(
                        "{name}: text_too_long: the text is {} bytes; the cap is {cap} bytes",
                        text.len()
                    )));
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn check_schema(schema: &Value, value: &Value, path: &str, errors: &mut Vec<String>) {
    let Some(object) = schema.as_object() else {
        return;
    };
    if let Some(one_of) = object.get("oneOf").and_then(Value::as_array) {
        let matches = one_of
            .iter()
            .any(|candidate| check_schema_silent(candidate, value));
        if !matches {
            errors.push(format!("{path} does not match any allowed shape"));
            return;
        }
    }
    if let Some(expected) = object.get("type").and_then(Value::as_str) {
        let type_ok = match expected {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            _ => true,
        };
        if !type_ok {
            errors.push(format!("{path} must be a {expected}"));
            return;
        }
    }
    if let Some(enum_values) = object.get("enum").and_then(Value::as_array) {
        if !enum_values.iter().any(|allowed| allowed == value) {
            errors.push(format!("{path} is not one of the allowed values"));
            return;
        }
    }
    if let Some(text) = value.as_str() {
        let length = text.chars().count();
        if let Some(min) = object.get("minLength").and_then(Value::as_u64) {
            if (length as u64) < min {
                errors.push(format!("{path} must be at least {min} character(s)"));
            }
        }
        if let Some(max) = object.get("maxLength").and_then(Value::as_u64) {
            if (length as u64) > max {
                errors.push(format!("{path} must be at most {max} character(s)"));
            }
        }
    }
    if let Some(number) = value.as_f64() {
        let min = object.get("minimum").and_then(Value::as_f64);
        let max = object.get("maximum").and_then(Value::as_f64);
        match (min, max) {
            (Some(min), Some(max)) if number < min || number > max => {
                errors.push(format!(
                    "{path} must be between {} and {}",
                    display_bound(min),
                    display_bound(max)
                ));
            }
            (Some(min), _) if number < min => {
                errors.push(format!("{path} must be at least {}", display_bound(min)));
            }
            (_, Some(max)) if number > max => {
                errors.push(format!("{path} must be at most {}", display_bound(max)));
            }
            _ => {}
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(min) = object.get("minItems").and_then(Value::as_u64) {
            if (items.len() as u64) < min {
                errors.push(format!("{path} must have at least {min} item(s)"));
            }
        }
        if let Some(max) = object.get("maxItems").and_then(Value::as_u64) {
            if (items.len() as u64) > max {
                errors.push(format!("{path} must have at most {max} item(s)"));
            }
        }
        if let Some(item_schema) = object.get("items") {
            for (index, item) in items.iter().enumerate() {
                check_schema(item_schema, item, &format!("{path}[{index}]"), errors);
            }
        }
    }
    if let Some(map) = value.as_object() {
        if let Some(required) = object.get("required").and_then(Value::as_array) {
            for name in required.iter().filter_map(Value::as_str) {
                if !map.contains_key(name) {
                    errors.push(format!("missing field `{}`", bounded_arg_field(name)));
                }
            }
        }
        let properties = object.get("properties").and_then(Value::as_object);
        for (key, item) in map {
            let child_path = if path == "arguments" {
                bounded_arg_field(key)
            } else {
                format!("{path}.{}", bounded_arg_field(key))
            };
            match properties.and_then(|properties| properties.get(key)) {
                Some(child_schema) => check_schema(child_schema, item, &child_path, errors),
                None => match object.get("additionalProperties") {
                    Some(Value::Bool(false)) => {
                        // Never echo the unknown field name (it is caller bytes): name the
                        // declared arguments instead, as the capability's own refusal does.
                        let required_order = object
                            .get("required")
                            .and_then(Value::as_array)
                            .map(|names| {
                                names
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        let mut accepted_names = required_order;
                        if let Some(properties) = properties {
                            let mut rest: Vec<String> = properties
                                .keys()
                                .filter(|name| !accepted_names.iter().any(|known| known == *name))
                                .cloned()
                                .collect();
                            rest.sort();
                            accepted_names.extend(rest);
                        }
                        let accepted: Vec<String> = accepted_names
                            .iter()
                            .map(|name| format!("`{}`", bounded_arg_field(name)))
                            .collect();
                        if accepted.is_empty() {
                            errors.push("unknown argument".to_owned());
                        } else if accepted.len() == 1 {
                            errors.push(format!("unknown argument; it takes {}", accepted[0]));
                        } else {
                            let last = accepted.len() - 1;
                            errors.push(format!(
                                "unknown argument; it takes {} and {}",
                                accepted[..last].join(", "),
                                accepted[last]
                            ));
                        }
                    }
                    Some(additional) if additional.is_object() => {
                        check_schema(additional, item, &child_path, errors);
                    }
                    _ => {}
                },
            }
        }
    }
}

/// Whether a value matches a schema, without collecting diagnostics (for `oneOf`).
fn check_schema_silent(schema: &Value, value: &Value) -> bool {
    let mut errors = Vec::new();
    check_schema(schema, value, "value", &mut errors);
    errors.is_empty()
}
