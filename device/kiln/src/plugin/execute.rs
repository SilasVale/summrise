//! One validated tool call: the broker request, the CLI argv and the shaped outcome.
//!
//! Every remote operation is an `ssh.exec` request through the [`Executor`]; the host enforces
//! the argv policy and the destructive-consent token independently of what this plugin asks for.

use serde_json::{json, Map, Value};
use summrise_kiln::envelope::KIND_ERROR;
use summrise_plugin_sdk::{SdkError, SshExecRequest};

use super::artifacts::artifact_payload;
use super::constants::{MAX_OUTPUT_BYTES, MAX_RESULT_BYTES, TIMEOUT_MS};
use super::envelope::{argv_request_id, known_state, validate_envelope};
use super::outcome::safe_message;
use super::{argv_for, redact, Executor, ToolOutcome, ToolSpec, PROFILE};

/// Executes one validated call. The token comes from the host-injected MCP
/// metadata; the broker validates its destructive consent independently.
pub async fn execute(
    executor: &impl Executor,
    spec: &ToolSpec,
    arguments: &Map<String, Value>,
    call_token: &str,
) -> ToolOutcome {
    let argv = match argv_for(spec, arguments, call_token) {
        Ok(argv) => argv,
        Err(message) => return ToolOutcome::fail("invalid_arguments", message),
    };
    let request = SshExecRequest {
        // The broker binds its call token to the device-facing, namespaced
        // name; the host sends this plugin its bare name.
        tool_name: spec.advertised_name(),
        profile: PROFILE.to_owned(),
        argv: argv.clone(),
        timeout_ms: TIMEOUT_MS,
        max_output_bytes: MAX_OUTPUT_BYTES,
    };
    let response = match executor.exec(call_token, request).await {
        Ok(response) => response,
        Err(SdkError::Refused(message)) => {
            return ToolOutcome::fail("broker_refused", safe_message(&message, executor));
        }
        Err(SdkError::Timeout) | Err(SdkError::Io) | Err(SdkError::Protocol)
            if spec.name == "build.start" =>
        {
            // The remote CLI may have created the job before the channel was
            // lost. A dropped/invalid broker response is indistinguishable
            // from a lost acknowledgement, so hand the caller the exact id
            // back so it can reconcile.
            return ToolOutcome {
                payload: json!({
                    "code": "unknown",
                    "message": "the call may have created a job; retry build.start with this request_id to reconcile",
                    "state": "unknown",
                    "request_id": argv_request_id(&argv).unwrap_or(""),
                }),
                is_error: true,
            };
        }
        Err(error) => {
            return ToolOutcome::fail(
                "broker_unavailable",
                safe_message(&error.to_string(), executor),
            );
        }
    };
    if response.stdout_truncated
        || response.stderr_truncated
        || response.stdout.len() > MAX_OUTPUT_BYTES
    {
        return ToolOutcome::fail(
            "output_cap",
            "the remote output was truncated or exceeded the configured cap",
        );
    }
    let envelope: Value = match serde_json::from_str(&response.stdout) {
        Ok(value) => value,
        Err(_) => {
            return if response.exit_code != Some(0) {
                ToolOutcome::fail("remote_failed", "the remote command did not succeed")
            } else {
                ToolOutcome::fail("protocol", "the remote response was invalid")
            }
        }
    };
    if let Err(failure) = validate_envelope(spec, arguments, &envelope, &argv) {
        return failure;
    }
    // A typed failure is honoured even though the CLI exits nonzero for it;
    // only a successful envelope needs a zero exit status. Checking the exit
    // code first would collapse `not_found`, `busy`, `preflight_failed`, etc.
    // into `remote_failed` before their codes ever reached the MCP client.
    if envelope.get("ok") == Some(&Value::Bool(false)) {
        // `validate_envelope` has already required a safe, typed code. Never
        // collapse a CLI refusal into a generic protocol/remote_refused error.
        let code = envelope["code"].as_str().unwrap_or(KIND_ERROR);
        let message = envelope
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("the remote call failed");
        return ToolOutcome::fail(code, safe_message(message, executor));
    }
    if response.exit_code != Some(0) {
        return ToolOutcome::fail("remote_failed", "the remote command did not succeed");
    }
    let data = envelope.get("data").cloned().unwrap_or(Value::Null);
    let serialized = serde_json::to_string(&data).unwrap_or_default();
    if serialized.len() > MAX_RESULT_BYTES {
        return ToolOutcome::fail(
            "output_cap",
            "the remote result exceeded the configured cap",
        );
    }
    if envelope.get("ok") != Some(&Value::Bool(true)) {
        return ToolOutcome::fail("protocol", "the remote response was invalid");
    }

    let mut payload = match spec.name {
        "projects" => json!({"projects": data}),
        "preflight" => json!({"report": data}),
        "build.start" => {
            let Some(job_id) = data
                .get("job_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
            else {
                return ToolOutcome::fail("unknown_state", "no durable job was created");
            };
            // The id on the wire was computed exactly once by `argv_for`.
            let Some(sent_id) = argv_request_id(&argv) else {
                return ToolOutcome::fail("protocol", "the request id was not sent");
            };
            if data.get("request_id").and_then(Value::as_str) != Some(sent_id) {
                return ToolOutcome::fail(
                    "protocol",
                    "the remote response did not echo the request id",
                );
            }
            let state = data.get("state").and_then(Value::as_str).unwrap_or("");
            if !known_state(state) || state == "unknown" {
                return ToolOutcome::fail("unknown_state", "the job state is unknown");
            }
            json!({"job_id": job_id, "request_id": sent_id, "state": state})
        }
        "job.status" => {
            let state = data
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned();
            if !known_state(&state) || state == "unknown" {
                return ToolOutcome::fail("unknown_state", "the job state is unknown");
            }
            json!({"status": data})
        }
        "job.logs" => json!({"logs": data}),
        "job.cancel" => {
            let state = data
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned();
            if !known_state(&state) || state == "unknown" {
                return ToolOutcome::fail("unknown_state", "the cancellation state is unknown");
            }
            json!({"state": state})
        }
        "artifacts" => match artifact_payload(&data, arguments) {
            Ok(artifacts) => json!({"artifacts": artifacts}),
            Err(failure) => return failure,
        },
        _ => return ToolOutcome::fail("protocol", "the tool is unavailable"),
    };
    let mut secrets = executor.secrets();
    secrets.push(call_token.to_owned());
    payload = redact(&payload, &secrets);
    ToolOutcome::ok(payload)
}
