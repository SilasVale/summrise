//! `_meta.summrise` on `tools/call`: the explicit call-level Task binding fields.
//!
//! Only three fields are recognised: `task` (the task the call rides), `plan_step` (the index of
//! the plan step the call belongs to) and `client` (attribution a gateway stamped after capturing
//! `clientInfo`). A malformed object or an unknown key is a JSON-RPC `-32602` naming the field,
//! never echoing a value. A well-typed but out-of-range or non-integer `plan_step` is a tool-level
//! `plan_step_invalid` decided once the task is resolved (`mcp/task_lifecycle.rs`).

use serde_json::Value;
use summrise_core::ClientAttribution;

/// The `plan_step` field as parsed: absent, present but not a usable index, or a valid index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PlanStepMeta {
    /// The field was not sent.
    #[default]
    Absent,
    /// The field was sent but is not a non-negative integer: tool-level `plan_step_invalid`.
    Invalid,
    /// A non-negative integer index; range-checked against the resolved task's plan.
    Step(usize),
}

/// The explicit Task binding a `tools/call` may carry in `params._meta.summrise`.
#[derive(Clone, Debug, Default)]
pub(crate) struct CallMeta {
    /// The raw task id the client named; parsed and looked up by the gate (`task_unknown`).
    pub(crate) task: Option<String>,
    /// The plan step index the call belongs to.
    pub(crate) plan_step: PlanStepMeta,
    /// Server-stamped client attribution (`{name, version?}`), attribution only.
    pub(crate) client: Option<ClientAttribution>,
}

/// A bounded, printable rendering of an unrecognised field name for a `-32602` sentence: the
/// refusal names the field, never echoes an arbitrary string or value, and caps the name at 40
/// characters so a malformed `_meta` cannot smuggle a payload into the error.
fn bounded_field(name: &str) -> String {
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

/// Parse `params._meta.summrise`. `None` is an absent field, not an error.
///
/// Error messages name the field and never echo its value: a malformed binding cannot smuggle a
/// payload into an error sentence.
pub(crate) fn parse_call_meta(value: Option<&Value>) -> Result<CallMeta, String> {
    let Some(value) = value else {
        return Ok(CallMeta::default());
    };
    let Some(object) = value.as_object() else {
        return Err("params._meta.summrise must be an object".to_owned());
    };
    let mut meta = CallMeta::default();
    for (key, item) in object {
        match key.as_str() {
            "task" => {
                let Some(task) = item.as_str() else {
                    return Err(
                        "params._meta.summrise.task must be a string naming a task id".to_owned(),
                    );
                };
                meta.task = Some(task.to_owned());
            }
            "plan_step" => {
                meta.plan_step = match item.as_i64() {
                    Some(step) if step >= 0 => match usize::try_from(step) {
                        Ok(step) => PlanStepMeta::Step(step),
                        Err(_) => PlanStepMeta::Invalid,
                    },
                    _ => PlanStepMeta::Invalid,
                };
            }
            "client" => {
                let Some(client) = item.as_object() else {
                    return Err(
                        "params._meta.summrise.client must be an object {name, version?}"
                            .to_owned(),
                    );
                };
                for field in client.keys() {
                    if field != "name" && field != "version" {
                        return Err(format!(
                            "params._meta.summrise.client.{} is not a recognised field; \
                             allowed: name, version",
                            bounded_field(field)
                        ));
                    }
                }
                let name = match client.get("name") {
                    Some(Value::String(name)) => name.as_str(),
                    None => {
                        return Err(
                            "params._meta.summrise.client.name is required and must be a string"
                                .to_owned(),
                        )
                    }
                    Some(_) => {
                        return Err("params._meta.summrise.client.name must be a string".to_owned())
                    }
                };
                let version = match client.get("version") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(version)) => Some(version.as_str()),
                    Some(_) => {
                        return Err(
                            "params._meta.summrise.client.version must be a string".to_owned()
                        )
                    }
                };
                meta.client = ClientAttribution::sanitized(name, version);
            }
            other => {
                return Err(format!(
                    "params._meta.summrise.{} is not a recognised field; allowed: task, \
                     plan_step, client",
                    bounded_field(other)
                ));
            }
        }
    }
    Ok(meta)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_absent_meta_is_empty_and_the_three_fields_parse() {
        assert!(parse_call_meta(None).unwrap().task.is_none());
        let meta = parse_call_meta(Some(&json!({
            "task": "task-0123456789abcdef-abcdef-1",
            "plan_step": 2,
            "client": { "name": "DSH", "version": "1.2" }
        })))
        .unwrap();
        assert_eq!(meta.task.as_deref(), Some("task-0123456789abcdef-abcdef-1"));
        assert_eq!(meta.plan_step, PlanStepMeta::Step(2));
        let client = meta.client.unwrap();
        assert_eq!(client.name, "DSH");
        assert_eq!(client.version.as_deref(), Some("1.2"));

        // A non-integer or negative plan_step becomes the tool-level invalid marker.
        for bad in [json!("2"), json!(-1), json!(1.5), json!(null)] {
            assert_eq!(
                parse_call_meta(Some(&json!({ "plan_step": bad })))
                    .unwrap()
                    .plan_step,
                PlanStepMeta::Invalid
            );
        }
    }

    #[test]
    fn malformed_meta_is_refused_naming_the_field_and_never_the_value() {
        let cases = [
            (json!("SENTINEL"), "params._meta.summrise must be an object"),
            (
                json!({ "task": 7 }),
                "params._meta.summrise.task must be a string",
            ),
            (
                json!({ "sentinel": 1 }),
                "params._meta.summrise.sentinel is not a recognised field",
            ),
            (
                json!({ "client": "SENTINEL" }),
                "params._meta.summrise.client must be an object",
            ),
            (
                json!({ "client": { "name": 7 } }),
                "params._meta.summrise.client.name must be a string",
            ),
            (
                json!({ "client": { "name": "x", "version": 7 } }),
                "params._meta.summrise.client.version must be a string",
            ),
            (
                json!({ "client": { "name": "x", "token": "SENTINEL" } }),
                "params._meta.summrise.client.token is not a recognised field",
            ),
        ];
        for (value, expected) in cases {
            let error = parse_call_meta(Some(&value)).expect_err("malformed meta is refused");
            assert!(error.contains(expected), "{error:?} names {expected:?}");
            assert!(!error.contains("SENTINEL"), "{error} echoes a value");
        }
    }

    #[test]
    fn an_unknown_field_name_is_bounded_and_made_printable() {
        let huge = format!("{}SENTINEL", "x".repeat(500));
        let error = parse_call_meta(Some(&json!({ huge: 1 }))).expect_err("unknown field");
        assert!(
            error.len() < 200,
            "the unknown field name is bounded: {error:?}"
        );
        assert!(!error.contains("SENTINEL"), "the tail is cut: {error:?}");
        let bidi =
            parse_call_meta(Some(&json!({ "bad\u{202e}name": 1 }))).expect_err("unknown field");
        assert!(
            !bidi.contains('\u{202e}'),
            "the echo is printable: {bidi:?}"
        );
        assert!(bidi.contains("bad?name"), "{bidi:?}");
    }
}
