//! Kiln's MCP tool surface, driven exclusively through the Summrise broker.
//!
//! This module never opens an SSH connection, reads a profile, or inspects a
//! credential. Every remote operation is an `ssh.exec` request through the
//! [`summrise_plugin_sdk::PluginSdk`]; the host enforces the argv policy and
//! the destructive-consent token independently of what this plugin asks for.

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use summrise_kiln::envelope::{
    is_error_code, is_known_kind, FIELD_REQUEST_ID, KIND_ERROR, MAX_JOB_LOGS_CURSOR,
    MCP_JOB_LOGS_PAGE_BYTES,
};
// The MCP boundary reuses the CLI log redactor's key/value rules rather than
// keeping a second copy of them here.
use summrise_kiln::logs::{redact_value_or_key, SECRET_PREFIXES};
use summrise_plugin_sdk::{PluginSdk, SdkError, SshExecRequest, SshExecResponse};

mod tools;

use tools::{number, string};
// Three crate roots include this file, each using a different subset of the surface, so a
// given re-export is unused in at least one of them.
#[allow(unused_imports)]
pub use tools::{tool, tools_list, validate_arguments, ToolSpec, TOOLS};

/// The namespace the host prefixes onto every tool this plugin advertises.
pub const TOOL_NAMESPACE: &str = "kiln";
/// The only SSH profile the Kiln plugin may ask the broker to use.
pub const PROFILE: &str = "work-build";
/// The remote executable prefix, fixed by the broker's profile grant.
const REMOTE_KILN: &str = "/home/zhengsaisi/.local/bin/kiln";
/// Protocol-level output limit; also rechecked when reading the CLI response.
const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const TIMEOUT_MS: u64 = 10_000;
const MAX_RESULT_BYTES: usize = 64 * 1024;

/// A broker-backed executor. Implemented by the real SDK and by test doubles.
pub trait Executor {
    fn exec(
        &self,
        call_token: &str,
        request: SshExecRequest,
    ) -> impl std::future::Future<Output = Result<SshExecResponse, SdkError>> + Send;
    /// Values that must never be echoed back to an MCP client.
    fn secrets(&self) -> Vec<String>;
}

/// The production executor: the real SDK plus the endpoint we must redact.
pub struct PluginExecutor {
    sdk: PluginSdk,
    endpoint: String,
}

impl PluginExecutor {
    pub fn new(sdk: PluginSdk, endpoint: String) -> Self {
        Self { sdk, endpoint }
    }
}

impl Executor for PluginExecutor {
    async fn exec(
        &self,
        call_token: &str,
        request: SshExecRequest,
    ) -> Result<SshExecResponse, SdkError> {
        self.sdk.ssh_exec(call_token, request).await
    }

    fn secrets(&self) -> Vec<String> {
        vec![self.endpoint.clone()]
    }
}

/// Builds the exact CLI argv for a tool call. The executable is fixed here;
/// callers can never supply a path, shell, environment override, or profile.
pub fn argv_for(
    spec: &ToolSpec,
    args: &Map<String, Value>,
    call_token: &str,
) -> Result<Vec<String>, String> {
    let mut argv = vec![REMOTE_KILN.to_owned(), "--json".to_owned()];
    // Computed once: the id placed on the wire is the id every reply is
    // checked against. `build.start` keeps its historic position; the other
    // six tools get the same flag as a shared suffix.
    let sent_id = request_id(args, call_token);
    match spec.name {
        "projects" => argv.extend(["projects".to_owned(), "list".to_owned()]),
        "preflight" => argv.extend([
            "preflight".to_owned(),
            "--project".to_owned(),
            string(args, "project")?.to_owned(),
        ]),
        "build.start" => {
            argv.extend([
                "build".to_owned(),
                "start".to_owned(),
                "--project".to_owned(),
                string(args, "project")?.to_owned(),
                "--request-id".to_owned(),
                sent_id.clone(),
            ]);
            if args.contains_key("package") {
                argv.extend(["--package".to_owned(), string(args, "package")?.to_owned()]);
            }
            if let Some(jobs) = number(args, "jobs") {
                argv.extend(["--jobs".to_owned(), jobs.to_string()]);
            }
        }
        "job.status" => argv.extend([
            "job".to_owned(),
            "status".to_owned(),
            "--job".to_owned(),
            string(args, "job_id")?.to_owned(),
        ]),
        "job.logs" => {
            argv.extend([
                "job".to_owned(),
                "logs".to_owned(),
                "--job".to_owned(),
                string(args, "job_id")?.to_owned(),
            ]);
            if let Some(cursor) = number(args, "cursor") {
                if cursor > MAX_JOB_LOGS_CURSOR {
                    return Err("cursor is out of range".to_owned());
                }
                argv.extend(["--cursor".to_owned(), cursor.to_string()]);
            }
            // The CLI's 64 KiB default is for operators. An MCP call that
            // omits `limit` must get the 8 KiB page instead, or the serialized
            // envelope can trip the broker's output cap.
            let limit = match number(args, "limit") {
                Some(limit) => {
                    if limit == 0 || limit > MCP_JOB_LOGS_PAGE_BYTES as u64 {
                        return Err("limit is out of range".to_owned());
                    }
                    limit
                }
                None => MCP_JOB_LOGS_PAGE_BYTES as u64,
            };
            argv.extend(["--limit".to_owned(), limit.to_string()]);
        }
        "job.cancel" => argv.extend([
            "job".to_owned(),
            "cancel".to_owned(),
            "--job".to_owned(),
            string(args, "job_id")?.to_owned(),
        ]),
        "artifacts" => argv.extend([
            "artifacts".to_owned(),
            "list".to_owned(),
            "--job".to_owned(),
            string(args, "job_id")?.to_owned(),
        ]),
        _ => return Err("unknown tool".to_owned()),
    }
    if spec.name != "build.start" {
        argv.extend(["--request-id".to_owned(), sent_id]);
    }
    Ok(argv)
}

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// Preserves a caller-supplied idempotency key; otherwise derives a stable,
/// collision-resistant one from the call token and the requested arguments.
fn request_id(args: &Map<String, Value>, call_token: &str) -> String {
    if let Some(id) = args.get("request_id").and_then(Value::as_str) {
        return id.to_owned();
    }
    let mut hasher = Sha256::new();
    hasher.update(call_token.as_bytes());
    hasher.update(b"\0");
    hasher.update(serde_json::to_vec(args).unwrap_or_default());
    hasher.update(b"\0");
    hasher.update(NEXT_ID.fetch_add(1, Ordering::Relaxed).to_be_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("kiln-{}", &hex[..24])
}

/// A tool outcome: the structured MCP result payload and an error flag.
#[derive(Debug)]
pub struct ToolOutcome {
    pub payload: Value,
    pub is_error: bool,
}

impl ToolOutcome {
    fn ok(payload: Value) -> Self {
        Self {
            payload,
            is_error: false,
        }
    }

    fn fail(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            payload: json!({"code": code.into(), "message": message.into()}),
            is_error: true,
        }
    }
}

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

fn known_state(state: &str) -> bool {
    matches!(
        state,
        "queued" | "running" | "succeeded" | "failed" | "cancelled" | "unknown"
    )
}

/// The request id actually placed on the wire. It is computed once by
/// `argv_for`; reading it back here guarantees the echoed id is byte-for-byte
/// the one the remote side received.
fn argv_request_id(argv: &[String]) -> Option<&str> {
    argv.iter()
        .position(|arg| arg == "--request-id")
        .and_then(|index| argv.get(index + 1))
        .map(String::as_str)
}

/// Shared remote-response validator.
///
/// An `ok:false` envelope is a typed remote failure whatever its `kind`: a
/// valid `code` is preserved so `not_found`, `busy`, `preflight_failed`, etc.
/// reach the MCP client as themselves. Only a missing/malformed code is a
/// `protocol` failure. For `ok:true`, the `kind` must be exactly the expected
/// kind for this tool, and identifier fields — whenever present — must match
/// the ids the caller requested. The top-level `request_id` echo is matched
/// against the id actually placed on the argv, never against response data.
fn validate_envelope(
    spec: &ToolSpec,
    arguments: &Map<String, Value>,
    envelope: &Value,
    argv: &[String],
) -> Result<(), ToolOutcome> {
    let ok = match envelope.get("ok") {
        Some(Value::Bool(value)) => *value,
        _ => {
            return Err(ToolOutcome::fail(
                "protocol",
                "the remote response was invalid",
            ))
        }
    };
    if !ok {
        if !is_error_code(envelope.get("code").and_then(Value::as_str).unwrap_or("")) {
            return Err(ToolOutcome::fail(
                "protocol",
                "the remote response code was invalid",
            ));
        }
        return Ok(());
    }
    let kind = envelope.get("kind").and_then(Value::as_str).unwrap_or("");
    if !is_known_kind(kind) || kind != spec.kind {
        return Err(ToolOutcome::fail(
            "protocol",
            "the remote response kind was unexpected",
        ));
    }
    // The additive top-level echo is bound to the id actually sent on the
    // wire, not to a value taken from the response body. A reply naming a
    // different caller's id is refused before any of its data is published.
    if let Some(returned) = envelope.get(FIELD_REQUEST_ID).and_then(Value::as_str) {
        if argv_request_id(argv) != Some(returned) {
            return Err(ToolOutcome::fail(
                "wrong_target",
                "the remote response did not match the requested target",
            ));
        }
    }
    let data = envelope.get("data").unwrap_or(&Value::Null);
    for (field, requested) in [
        ("project", arguments.get("project")),
        ("job_id", arguments.get("job_id")),
        ("request_id", arguments.get("request_id")),
    ] {
        let Some(requested) = requested else { continue };
        let Some(Value::String(returned)) = data.get(field) else {
            continue;
        };
        if returned != requested.as_str().unwrap_or_default() {
            return Err(ToolOutcome::fail(
                "wrong_target",
                "the remote response did not match the requested target",
            ));
        }
    }
    Ok(())
}

const MAX_ARTIFACT_ITEMS: usize = 1000;
const MAX_ARTIFACT_BYTES: u64 = 512 * 1024 * 1024;

/// Rechecks an artifact envelope at the MCP boundary. V1 never truncates a
/// collection — the collector refuses above 1000 entries — so there is no
/// `truncated` flag to echo, and any deviation fails closed.
fn artifact_payload(data: &Value, arguments: &Map<String, Value>) -> Result<Value, ToolOutcome> {
    let invalid = || ToolOutcome::fail("artifacts_invalid", "the artifact manifest was invalid");
    let requested = arguments
        .get("job_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    if requested.is_empty() || data.get("job_id").and_then(Value::as_str) != Some(requested) {
        return Err(invalid());
    }
    let Some(items) = data.get("items").and_then(Value::as_array) else {
        return Err(invalid());
    };
    if items.len() > MAX_ARTIFACT_ITEMS
        || data.get("total").and_then(Value::as_u64) != Some(items.len() as u64)
    {
        return Err(invalid());
    }
    let mut checked = Vec::with_capacity(items.len());
    for item in items {
        let Some(entry) = item.as_object() else {
            return Err(invalid());
        };
        if entry.len() != 3
            || !entry.contains_key("relative_path")
            || !entry.contains_key("len")
            || !entry.contains_key("sha256")
        {
            return Err(invalid());
        }
        let Some(relative) = entry["relative_path"].as_str() else {
            return Err(invalid());
        };
        if relative.is_empty()
            || relative.len() > 512
            || relative.starts_with('/')
            || relative.contains('\\')
            || relative.split('/').any(|part| part == "..")
        {
            return Err(invalid());
        }
        let Some(len) = entry["len"].as_u64() else {
            return Err(invalid());
        };
        if len > MAX_ARTIFACT_BYTES {
            return Err(invalid());
        }
        let Some(digest) = entry["sha256"].as_str() else {
            return Err(invalid());
        };
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid());
        }
        checked.push(json!({
            "relative_path": relative,
            "len": len,
            "sha256": digest,
        }));
    }
    Ok(json!({"job_id": requested, "items": checked, "total": items.len()}))
}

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

fn safe_message(message: &str, executor: &impl Executor) -> String {
    let secrets = executor.secrets();
    let value = redact(
        &Value::String(message.chars().take(256).collect()),
        &secrets,
    );
    value.as_str().unwrap_or("the call failed").to_owned()
}
