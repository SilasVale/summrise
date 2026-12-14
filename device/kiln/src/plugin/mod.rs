//! Kiln's MCP tool surface, driven exclusively through the Summrise broker.
//!
//! This module never opens an SSH connection, reads a profile, or inspects a
//! credential. Every remote operation is an `ssh.exec` request through the
//! [`summrise_plugin_sdk::PluginSdk`]; the host enforces the argv policy and
//! the destructive-consent token independently of what this plugin asks for.

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use summrise_plugin_sdk::{PluginSdk, SdkError, SshExecRequest, SshExecResponse};

mod argv;
mod envelope;
mod execute;
mod redaction;
mod tools;

// Three crate roots include this file, each using a different subset of the surface, so a
// given re-export is unused in at least one of them.
pub use argv::argv_for;
pub use execute::execute;
pub use redaction::redact;
#[allow(unused_imports)]
pub use tools::{tool, tools_list, validate_arguments, ToolSpec, TOOLS};

/// The namespace the host prefixes onto every tool this plugin advertises.
pub const TOOL_NAMESPACE: &str = "kiln";
/// The only SSH profile the Kiln plugin may ask the broker to use.
pub const PROFILE: &str = "work-build";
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

fn safe_message(message: &str, executor: &impl Executor) -> String {
    let secrets = executor.secrets();
    let value = redact(
        &Value::String(message.chars().take(256).collect()),
        &secrets,
    );
    value.as_str().unwrap_or("the call failed").to_owned()
}
