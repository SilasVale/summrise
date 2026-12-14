//! The broker's wire shapes: the one request kind, its answer, the safe refusal and the audit row.
//!
//! Every type here is serde-only: the transport framing and the decision that fills them live in
//! the parent module, so a shape change cannot silently move a trust decision.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshExecRequest {
    pub broker_token: String,
    pub tool_name: String,
    pub profile: String,
    pub argv: Vec<String>,
    pub timeout_ms: u64,
    pub max_output_bytes: usize,
    pub call_token: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum BrokerRequest {
    #[serde(rename = "ssh.exec")]
    SshExec(SshExecRequest),
}

#[derive(Serialize)]
#[serde(deny_unknown_fields)]
pub struct SshExecResponse {
    pub ok: bool,
    pub kind: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u128,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

#[derive(Serialize)]
#[serde(deny_unknown_fields)]
pub struct SafeBrokerError {
    pub ok: bool,
    pub kind: String,
    pub message: String,
}

impl SafeBrokerError {
    pub(super) fn new(message: &str) -> Self {
        Self {
            ok: false,
            kind: "refused".to_owned(),
            message: message.to_owned(),
        }
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum BrokerResponse {
    Ok(SshExecResponse),
    Refused(SafeBrokerError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditCommandClass {
    ReadOnly,
    Destructive,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditOutcome {
    Success,
    Refused,
    Failed,
}

/// The only broker audit projection: no argv, host, key path, environment, tool name, or token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BrokerAudit {
    pub plugin_id: String,
    pub profile_id: Option<String>,
    pub command_class: AuditCommandClass,
    pub outcome: AuditOutcome,
    pub duration_ms: u128,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

#[cfg(test)]
mod tests;
