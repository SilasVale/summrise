//! The mesh target's internal unary read route (S4b T2): `journal.read`, `journal.day` and
//! `journal.get`, called directly at the target.
//!
//! One `Kind::Req` frame carrying the raw payload sibling `"read": {"route": "<route>"}` (beside
//! the `mcp` request, the child grant, the signed route and a trace) is admitted once by the same
//! `remote::admit_mesh` pass every mesh call runs. The admitted tool must be exactly the read's
//! route, and the frame must carry a grant and its route: a token- or principal-admitted frame is
//! refused in `mesh::answer` before this module runs.
//!
//! Under that one admission, one audit allow pair spans the read (`audit_read_open` /
//! `audit_read_close`); the capability runs directly through `capabilities::journal::call` with
//! **no MCP dispatch** (`tools/call` never reaches the registry, so no `mcp` row and no second
//! pair), **no journal rows** are written (`call.*` never happens), and no payload body crosses
//! the audit row. The answer is `{"id", "result": <capability document>}` (or `{"id", "error"}`):
//! the hub's reader parses the capability document, never a `tools/call` text envelope.
//!
//! Closed refusals before the capability: an unknown/missing `read` route, a tool/route mismatch or
//! a malformed frame writes one deny pair and an error envelope (`-32001`, the admission refusal
//! code); an audit begin that cannot be written refuses the same way with no pair. A capability
//! refusal (`ToolError`) closes the allow pair with its closed `error_kind` and answers
//! `-32602`/`-32603`. A capability document that would exceed the mesh frame bound answers
//! `read_too_large` and closes the pair; the document is never truncated.

use serde_json::{json, Value};

use summrise_mesh::frame::MAX_FRAME_BYTES;

use super::{Arrival, DeviceServer, RemoteFrame};
use crate::mcp::ToolError;

/// The payload sibling that marks an internal unary read.
pub(crate) const READ_MEMBER: &str = "read";

/// The closed set of internal read routes: the journal capability's three unary reads.
pub(crate) const READ_ROUTES: [&str; 3] = ["journal.read", "journal.day", "journal.get"];

/// The closed error code a target answers when the capability's document would not fit one mesh
/// frame (1 MiB). The hub maps it to the closed 502 `read_too_large`.
pub(crate) const READ_TOO_LARGE_CODE: i32 = -32004;

/// The closed message paired with [`READ_TOO_LARGE_CODE`].
pub(crate) const READ_TOO_LARGE_MESSAGE: &str = "read_too_large";

/// JSON-RPC invalid-params code (a capability argument refusal).
const INVALID_PARAMS_CODE: i32 = -32602;
/// JSON-RPC internal-error code (a capability refusal the call could not carry out).
const INTERNAL_ERROR_CODE: i32 = -32603;

/// Answer one admitted `read` frame at the target.
///
/// Runs after `remote::admit_mesh` passed for this frame (the caller checked that the admitted
/// authority is a grant). Returns the one `{id, result|error}` payload the caller sends as the
/// `Kind::Res` answer.
pub(crate) async fn answer(
    server: &DeviceServer,
    peer: &str,
    frame: &RemoteFrame,
    payload: &Value,
) -> Value {
    let request_id = frame
        .mcp
        .as_ref()
        .and_then(|mcp| mcp.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    let tool = frame
        .mcp
        .as_ref()
        .and_then(crate::remote::requested_tool)
        .unwrap_or("(unknown)");

    let refuse = |detail: &'static str, message: &'static str| {
        let request_id = request_id.clone();
        async move {
            server
                .audit_refused(tool, detail, Arrival::Mesh, Some(peer))
                .await;
            error_answer(
                frame.id,
                request_id,
                crate::remote::GRANT_REFUSAL_CODE,
                message,
            )
        }
    };

    // 1. The marker names one closed route, the request's tool is that route, and the arguments
    // are an object. Everything before the pair is a malformed read request: one deny pair.
    let Some(marker) = payload.get(READ_MEMBER).and_then(Value::as_object) else {
        return refuse("read_malformed", "the read marker is malformed").await;
    };
    let Some(route) = marker.get("route").and_then(Value::as_str) else {
        return refuse("read_malformed", "the read marker names no route").await;
    };
    if !READ_ROUTES.contains(&route) {
        return refuse(
            "read_route_unknown",
            "the read route is not one this device serves",
        )
        .await;
    }
    if tool != route {
        return refuse(
            "read_tool_mismatch",
            "the read route does not name the request's tool",
        )
        .await;
    }
    let arguments = frame
        .mcp
        .as_ref()
        .and_then(|mcp| mcp.get("params"))
        .and_then(|params| params.get("arguments"))
        .and_then(Value::as_object)
        .cloned();
    let Some(arguments) = arguments else {
        return refuse("read_malformed", "a read names its arguments as an object").await;
    };

    // 2. One allow pair for the admitted read. A begin the log refuses is a pre-capability
    // refusal with no pair (the target never ran anything).
    let Some(audit_id) = server
        .audit_read_open(route, Arrival::Mesh, Some(peer), frame.trace.as_deref())
        .await
    else {
        return error_answer(
            frame.id,
            request_id,
            crate::remote::GRANT_REFUSAL_CODE,
            "the audit log is unwritable",
        );
    };

    // 3. The capability directly, not the MCP registry.
    let (answer, end) =
        match crate::capabilities::journal::call(route, arguments, server.bus().as_deref()) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(document) => {
                    let answer = json!({ "id": frame.id, "result": document });
                    if frame_len(frame.id, &answer) > MAX_FRAME_BYTES {
                        (
                            error_answer(
                                frame.id,
                                request_id,
                                READ_TOO_LARGE_CODE,
                                READ_TOO_LARGE_MESSAGE,
                            ),
                            (false, Some("read_too_large")),
                        )
                    } else {
                        (answer, (true, None))
                    }
                }
                Err(_) => (
                    error_answer(
                        frame.id,
                        request_id,
                        INTERNAL_ERROR_CODE,
                        "the journal capability answered an unreadable document",
                    ),
                    (false, Some("internal")),
                ),
            },
            Err(error) => {
                let (kind, code, message): (&'static str, i32, String) = match &error {
                    ToolError::Arguments(message) | ToolError::ArgumentsNamed { message, .. } => {
                        ("arguments", INVALID_PARAMS_CODE, message.clone())
                    }
                    ToolError::Refused(message) => {
                        ("refused", INTERNAL_ERROR_CODE, message.clone())
                    }
                    ToolError::ExecutedFailure { message, .. } => {
                        ("executed_failure", INTERNAL_ERROR_CODE, message.clone())
                    }
                    ToolError::Declined { message, .. } => {
                        ("refused", INTERNAL_ERROR_CODE, message.clone())
                    }
                    ToolError::Internal(message) => {
                        ("internal", INTERNAL_ERROR_CODE, message.clone())
                    }
                };
                (
                    error_answer(frame.id, request_id, code, &message),
                    (false, Some(kind)),
                )
            }
        };
    server
        .audit_read_close(audit_id, end.0, end.1, Arrival::Mesh, Some(peer))
        .await;
    answer
}

/// One JSON-RPC error answer payload in the mesh answer's exact shape.
fn error_answer(frame_id: u64, request_id: Value, code: i32, message: &str) -> Value {
    json!({
        "id": frame_id,
        "error": crate::remote::jsonrpc_error(request_id, code, message),
    })
}

/// The serialized size of one `Kind::Res` answer frame, measured on the exact bytes the mesh would
/// send with the request's own id (`handle_channel` frames the reply with `frame.id`). `usize::MAX`
/// when the answer cannot serialize (never true for a JSON value).
fn frame_len(frame_id: u64, payload: &Value) -> usize {
    let frame = summrise_mesh::Frame {
        kind: summrise_mesh::Kind::Res,
        id: frame_id,
        payload: payload.clone(),
    };
    serde_json::to_vec(&frame)
        .map(|encoded| encoded.len())
        .unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_closed_route_set_is_the_three_unary_journal_reads() {
        assert_eq!(READ_ROUTES, ["journal.read", "journal.day", "journal.get"]);
        assert_eq!(READ_MEMBER, "read");
        assert_eq!(READ_TOO_LARGE_CODE, -32004);
        assert_eq!(READ_TOO_LARGE_MESSAGE, "read_too_large");
    }

    #[test]
    fn an_error_answer_is_the_mesh_answer_shape() {
        let answer = error_answer(7, json!(3), READ_TOO_LARGE_CODE, READ_TOO_LARGE_MESSAGE);
        assert_eq!(answer["id"], 7);
        assert_eq!(answer["error"]["jsonrpc"], "2.0");
        assert_eq!(answer["error"]["id"], 3);
        assert_eq!(answer["error"]["error"]["code"], -32004);
        assert_eq!(answer["error"]["error"]["message"], "read_too_large");
        assert!(answer.get("result").is_none());
    }

    #[test]
    fn a_large_answer_frame_is_measured_on_the_exact_wire_bytes() {
        // A small document fits well under 1 MiB; a megabyte of rows does not.
        let small = json!({ "id": 1, "result": { "journal": true, "rows": [] } });
        assert!(frame_len(1, &small) < MAX_FRAME_BYTES);
        let large = json!({
            "id": 1,
            "result": { "rows": vec![json!({ "payload": "x".repeat(1024) }); 1_100] },
        });
        assert!(frame_len(1, &large) > MAX_FRAME_BYTES);
    }

    #[test]
    fn a_frame_near_the_bound_is_measured_with_the_real_answer_id() {
        // A `Kind::Res` frame whose payload is exactly at the cap when measured with a 1-byte id
        // is over it with a 20-digit request id: the answer frame carries `frame.id`, so the
        // measure must use it too (id 0 measured such an answer as fitting, then `send_frame`
        // refused it after the pair had already closed `ok: true`).
        let skeleton = json!({ "id": u64::MAX, "result": { "blob": "" } });
        let zero = summrise_mesh::Frame {
            kind: summrise_mesh::Kind::Res,
            id: 0,
            payload: skeleton,
        };
        let fill = MAX_FRAME_BYTES
            - serde_json::to_vec(&zero)
                .expect("the frame serializes")
                .len();
        let payload = json!({ "id": u64::MAX, "result": { "blob": "x".repeat(fill) } });
        let wire = |id: u64| {
            serde_json::to_vec(&summrise_mesh::Frame {
                kind: summrise_mesh::Kind::Res,
                id,
                payload: payload.clone(),
            })
            .expect("the frame serializes")
            .len()
        };
        assert_eq!(wire(0), MAX_FRAME_BYTES, "id 0 fits exactly at the cap");
        assert_eq!(frame_len(0, &payload), wire(0));
        assert_eq!(
            wire(u64::MAX),
            MAX_FRAME_BYTES + 19,
            "the real 20-digit id makes the same answer 19 bytes larger"
        );
        assert_eq!(frame_len(u64::MAX, &payload), wire(u64::MAX));
        assert!(frame_len(u64::MAX, &payload) > MAX_FRAME_BYTES);
    }
}
