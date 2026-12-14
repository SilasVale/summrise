//! The capability surface: the tool names the MCP registry dispatches, the
//! call entry point, the wire rows, and the bidirectional pump they share.
//!
//! Extracted from `forward.rs`; the parent re-exports the public names, so
//! `forward::owns/names/call/forward_row/...` paths and behavior are unchanged.

use super::*;

/// Carry bytes between a client and the far stream, in BOTH directions, each ending on its own EOF.
pub async fn pipe_bidirectional<A, B>(client: A, far: B) -> std::io::Result<()>
where
    A: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
    B: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
{
    use tokio::io::AsyncWriteExt as _;
    let (mut client_read, mut client_write) = tokio::io::split(client);
    let (mut far_read, mut far_write) = tokio::io::split(far);

    let to_far = async {
        tokio::io::copy(&mut client_read, &mut far_write).await?;
        // The client has no more input; the far side must learn that by the write half closing,
        // not by the whole connection going away.
        far_write.shutdown().await
    };
    let to_client = async {
        tokio::io::copy(&mut far_read, &mut client_write).await?;
        client_write.shutdown().await
    };
    let (a, b) = tokio::join!(to_far, to_client);
    a?;
    b
}

// ---------------------------------------------------------------------------------------------
// The declaration's implementation: the device side of `summrise_core::capabilities::forward`.
// ---------------------------------------------------------------------------------------------

use serde_json::{Map, Value};

use crate::mcp::{parse, ToolError};
use summrise_core::capabilities::forward::CAPABILITY;

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    CAPABILITY.tools.iter().map(|tool| tool.name)
}

/// Run one of this capability's tools against the rule registry.
pub fn call(
    forwards: &Arc<ForwardRegistry>,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<String, ToolError> {
    match tool {
        "forward.add" => {
            let arguments: ForwardAddArgs = parse(arguments, tool)?;
            let spec = RuleSpec::parse_supervised(
                &arguments.name,
                &arguments.listen,
                &arguments.target,
                &arguments.via,
                arguments.auth,
                arguments.host_key.as_deref(),
                arguments.supervise,
            )
            .map_err(|message| refused(tool, ForwardError::Refused { message }))?;
            // B1: an endpoint outside the allowlist is refused at ADD with a typed policy reason —
            // it is observed from the file, not guessed from a missing field.
            forwards
                .check_allowlist(&spec)
                .map_err(|message| refused(tool, ForwardError::Refused { message }))?;
            let rule = forwards.add(&spec).map_err(|error| refused(tool, error))?;
            Ok(json!(rule).to_string())
        }
        "forward.remove" => {
            let arguments: ForwardNameArgs = parse(arguments, tool)?;
            let removed = forwards
                .remove(&arguments.name)
                .map_err(|error| refused(tool, error))?;
            Ok(json!({ "removed": removed }).to_string())
        }
        "forward.list" => {
            let state: Vec<Value> = forwards.wire_rows();
            Ok(Value::Array(state).to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the forward capability does not declare this tool"
        ))),
    }
}

/// One rule's view, shared with the test that asserts its keys.
pub(crate) fn forward_row(row: ForwardState) -> Value {
    json!({
        "name": row.name,
        "listen": row.listen,
        "target": row.target,
        "via": row.via,
        "listening": row.listening,
        "since_ms": row.since_ms,
        "attempts": row.attempts,
        "connections": row.connections,
        "last_error": row.last_error,
    })
}

/// The B2 view: the nine legacy keys unchanged, plus five additive facts. Kept separate from
/// [`forward_row`] so the nine-key contract — and the test that reads both sides of it — stays
/// intact while `forward.list` carries enough health for one read to answer the console.
pub(crate) fn forward_list_row(state: ForwardState, extras: ForwardWireExtras) -> Value {
    let mut row = forward_row(state);
    let object = row
        .as_object_mut()
        .expect("forward_row always builds an object");
    let last_probe_ms = extras.health.as_ref().and_then(|view| view.last_probe_ms);
    let health = match extras.health {
        Some(view) => json!({
            "target": view.target,
            "state": view.state,
            "last_probe_ms": view.last_probe_ms,
            "reason": view.reason.as_str(),
        }),
        None => Value::Null,
    };
    object.insert("health".to_owned(), health);
    object.insert("restarts".to_owned(), json!(extras.restarts));
    object.insert("last_probe_ms".to_owned(), json!(last_probe_ms));
    object.insert("supervised".to_owned(), json!(extras.supervised));
    object.insert("blocked_reason".to_owned(), json!(extras.blocked_reason));
    row
}

fn refused(tool: &str, error: impl std::fmt::Display) -> ToolError {
    ToolError::Refused(format!("{tool}: {error}"))
}

/// The arguments `forward.add` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ForwardAddArgs {
    name: String,
    listen: String,
    target: String,
    via: String,
    /// How the `via` connection authenticates. A rule outlives the caller, so the credential is
    /// stored with it — there is no session to inherit one from.
    auth: Auth,
    /// The fingerprint `via`'s key must match. Absent leaves it to the device's `known_hosts`.
    #[serde(default)]
    host_key: Option<String>,
    /// Opt-in supervisor. Absent keeps the legacy rule and its byte-identical behaviour; the
    /// field is defaulted so an old client's argument list still parses under
    /// `deny_unknown_fields`.
    #[serde(default)]
    supervise: Option<SuperviseConfig>,
}

/// The arguments `forward.remove` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ForwardNameArgs {
    name: String,
}
