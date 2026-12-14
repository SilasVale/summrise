//! How a door names the request it is presenting, and the audience checks made against it.
//!
//! Split from `principal.rs` (third cut, first half). `super::*` brings the parent imports.

use super::*;

/// The request a holder proof is bound to, as the door serving it knows it.
///
/// A door hands over the request itself, never a hash it computed: the verifier hashes exactly the
/// bytes the design's §3 names, so a door cannot pass a hash that does not belong to the call it
/// runs. Each variant hashes what identifies the call, and nothing else - no correlation id, no
/// header value, no query secret.
#[derive(Clone, Copy, Debug)]
pub(crate) enum RequestBinding<'a> {
    /// An MCP frame: the JSON-RPC request. `method` and `params` are hashed; `id` and `jsonrpc`
    /// are correlation, not the call, and an absent `params` is the JSON `null`.
    Mcp(&'a Value),
    /// A WebSocket handshake for the ops or panel door: the request path, with no query.
    WsOpen(&'a str),
    /// A page API call: the method, the path and the parsed body (nothing when there is none).
    PageApi {
        method: &'a str,
        path: &'a str,
        body: Option<&'a Value>,
    },
}

impl RequestBinding<'_> {
    /// The 64-hex lowercase hash the holder signs into `proof.request_hash`.
    pub(crate) fn hash(&self) -> String {
        let text = match self {
            RequestBinding::Mcp(request) => {
                let method = request.get("method").cloned().unwrap_or_default();
                let params = request.get("params").cloned().unwrap_or_default();
                canonical_json(json!({ "method": method, "params": params }))
            }
            RequestBinding::WsOpen(path) => format!("ws-open\n{path}"),
            RequestBinding::PageApi { method, path, body } => {
                let body = match body {
                    Some(body) => canonical_json((*body).clone()),
                    None => String::new(),
                };
                format!("{method}\n{path}\n{body}")
            }
        };
        let mut hasher = Sha256::new();
        hasher.update(text.as_bytes());
        encode_hex(&hasher.finalize())
    }
}

/// The id a door addresses, for audience matching. A page door carries a 32-hex page id.
fn door_id(target: &str) -> Option<&str> {
    let (door, id) = target.split_once(':')?;
    match door {
        "ops" | "panel" | "mcp" if id.len() == 64 => Some(id),
        "page" if id.len() == 32 => Some(id),
        _ => None,
    }
}

/// Whether the signed audience names this door. A service audience is for the MCP service door in
/// v1; the `services` claim is checked against that named service at step 9.
pub(crate) fn audience_matches(audience: &Audience, target: &str) -> bool {
    match audience {
        Audience::Workspace => true,
        Audience::Device(id) => door_id(target) == Some(id.as_str()),
        Audience::Service(_) => target.starts_with("mcp:"),
    }
}

/// Strict mode admits only an assertion narrowed to this exact device, never a workspace-wide
/// one (D5). A service audience does not narrow to a device either.
pub(crate) fn narrows_to_device(audience: &Audience, target: &str) -> bool {
    matches!(audience, Audience::Device(id) if door_id(target) == Some(id.as_str()))
}

/// A member may use a page door but cannot call a service (design §2).
pub(crate) fn is_service_door(target: &str) -> bool {
    target.starts_with("mcp:") || target.starts_with("service:")
}
