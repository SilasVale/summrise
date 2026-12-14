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
mod artifacts;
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

fn safe_message(message: &str, executor: &impl Executor) -> String {
    let secrets = executor.secrets();
    let value = redact(
        &Value::String(message.chars().take(256).collect()),
        &secrets,
    );
    value.as_str().unwrap_or("the call failed").to_owned()
}
