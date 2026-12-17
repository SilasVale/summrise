//! The group control protocol: the one JSON envelope that travels over the mesh and the host's
//! local page call, the op table, and the stable error codes.
//!
//! Request payload (`Kind::Req` over the mesh, or the in-process local admin call):
//! `{"group":{"op":"<op>","params":{...},"id":<u64>}}`. Answer payload:
//! `{"group":{"ok":true,"op":"...","id":<u64>,"result":{...}}}` or
//! `{"group":{"ok":false,"op":"...","id":<u64>,"error":{"code":"...","message":"..."}}}`.
//!
//! The frame never names the caller: the host authorizes by the mesh-authenticated peer id
//! (or by the local loopback operator proof for the in-process admin path). Any extra frame or
//! params field is ignored and can never claim an identity, a role or a token.

use serde_json::{json, Map, Value};

/// The one top-level member that marks a payload as a group frame.
pub const GROUP_KEY: &str = "group";

/// The longest op name a request may carry before it is refused as malformed.
pub const MAX_OP_CHARS: usize = 64;

/// The stable error codes this module answers with.
///
/// Control-handler 4xx refusals keep the handler's own code (for example
/// `workspace_policy_denied`, `no_such_token`, `too_many_codes`); the codes below are the group
/// layer's own closed set.
pub mod codes {
    /// Malformed frame or params (never audited).
    pub const INVALID_REQUEST: &str = "invalid_request";
    /// The op is not in [`super::GroupOp::ALL`] (never audited).
    pub const UNKNOWN_OP: &str = "unknown_op";
    /// The caller peer is neither the host, a group role holder, nor a registered device.
    pub const NOT_ENROLLED: &str = "not_enrolled";
    /// A registered device without a group role asked for a member/admin op.
    pub const NOT_A_MEMBER: &str = "not_a_member";
    /// A member (or registered non-member) asked for an admin op.
    pub const ADMIN_REQUIRED: &str = "admin_required";
    /// A join or pairing code is unknown, used, expired, or of the wrong kind.
    pub const INVALID_CODE: &str = "invalid_code";
    /// The live outstanding code cap was reached.
    pub const TOO_MANY_CODES: &str = "too_many_codes";
    /// The action would leave the group with zero admins.
    pub const LAST_ADMIN: &str = "last_admin";
    /// The host machine cannot be removed from (or leave) its own group.
    pub const HOST_PROTECTED: &str = "host_protected";
    /// The remove target is neither a registered device nor a group role holder.
    pub const NO_SUCH_MACHINE: &str = "no_such_machine";
    /// The group name is empty, too long, or carries a control character.
    pub const INVALID_NAME: &str = "invalid_name";
    /// `group.json` could not be written; memory state is unchanged.
    pub const STORAGE_ERROR: &str = "storage_error";
    /// The control handler answered 5xx/401 or an unexpected shape.
    pub const CONTROL_UNAVAILABLE: &str = "control_unavailable";
    /// The `audit` op was called on a host with no audit index attached.
    pub const AUDIT_UNAVAILABLE: &str = "audit_unavailable";
    /// The `mcp` op was called on a host with no MCP hook wired.
    pub const MCP_UNAVAILABLE: &str = "mcp_unavailable";
}

/// One closed group error: a stable wire code plus a sentence a page can show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupError {
    /// Stable wire code (group code or a control handler pass-through code).
    pub code: String,
    /// Operator-facing sentence; never carries a code, hash or token.
    pub message: String,
}

impl GroupError {
    /// Build one error from a wire code and a sentence.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        GroupError {
            code: code.into(),
            message: message.into(),
        }
    }

    /// Whether this error's code equals `code`.
    pub fn is(&self, code: &str) -> bool {
        self.code == code
    }
}

impl std::fmt::Display for GroupError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for GroupError {}

/// The sixteen group ops (v1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GroupOp {
    /// Membership, group facts and this host's view for the caller.
    Status,
    /// The group machines merged from the control fleet, roles and presence.
    Fleet,
    /// A window or day of the hub audit index.
    Audit,
    /// A group MCP call through the host's MCP hook.
    Mcp,
    /// List the workspace's AI tokens (admin).
    TokensList,
    /// Mint one AI token (admin).
    TokensCreate,
    /// Revoke one AI token (admin).
    TokensRevoke,
    /// Mint a one-time join code (admin).
    Enroll,
    /// Mint a one-time admin pairing code (admin).
    Pair,
    /// Redeem an admin pairing code (registered device).
    PairRedeem,
    /// Join the group with a one-time join code (registered device).
    Join,
    /// Rename the group (admin).
    Rename,
    /// Remove one machine from the group and the workspace (admin).
    MachinesRemove,
    /// Leave the group (member/admin).
    Leave,
    /// Read the epoch/custody facts.
    Epoch,
    /// Bump this device's presence.
    Heartbeat,
}

impl GroupOp {
    /// Every op, in the order the protocol documents them.
    pub const ALL: [GroupOp; 16] = [
        GroupOp::Status,
        GroupOp::Fleet,
        GroupOp::Audit,
        GroupOp::Mcp,
        GroupOp::TokensList,
        GroupOp::TokensCreate,
        GroupOp::TokensRevoke,
        GroupOp::Enroll,
        GroupOp::Pair,
        GroupOp::PairRedeem,
        GroupOp::Join,
        GroupOp::Rename,
        GroupOp::MachinesRemove,
        GroupOp::Leave,
        GroupOp::Epoch,
        GroupOp::Heartbeat,
    ];

    /// The wire spelling of this op.
    pub fn as_str(self) -> &'static str {
        match self {
            GroupOp::Status => "status",
            GroupOp::Fleet => "fleet",
            GroupOp::Audit => "audit",
            GroupOp::Mcp => "mcp",
            GroupOp::TokensList => "tokens.list",
            GroupOp::TokensCreate => "tokens.create",
            GroupOp::TokensRevoke => "tokens.revoke",
            GroupOp::Enroll => "enroll",
            GroupOp::Pair => "pair",
            GroupOp::PairRedeem => "pair.redeem",
            GroupOp::Join => "join",
            GroupOp::Rename => "rename",
            GroupOp::MachinesRemove => "machines.remove",
            GroupOp::Leave => "leave",
            GroupOp::Epoch => "epoch",
            GroupOp::Heartbeat => "heartbeat",
        }
    }

    /// Parse one wire op name; `None` for an unknown op.
    pub fn parse(text: &str) -> Option<GroupOp> {
        GroupOp::ALL.into_iter().find(|op| op.as_str() == text)
    }

    /// Whether the op requires the caller's group role to be `admin`.
    pub fn requires_admin(self) -> bool {
        matches!(
            self,
            GroupOp::TokensList
                | GroupOp::TokensCreate
                | GroupOp::TokensRevoke
                | GroupOp::Enroll
                | GroupOp::Pair
                | GroupOp::Rename
                | GroupOp::MachinesRemove
        )
    }

    /// Whether the op requires a group role (member or admin) rather than only being registered.
    ///
    /// `status` answers a registered non-member with `{joined:false, registered:true}`; `join`
    /// and `pair.redeem` are the two registered-device bootstrap ops.
    pub fn requires_membership(self) -> bool {
        !matches!(self, GroupOp::Status | GroupOp::Join | GroupOp::PairRedeem)
    }
}

/// Whether `payload` carries a top-level `"group"` member (any value). The mesh handler calls
/// [`super::GroupHost::handle_rpc`] for those payloads and routes everything else as before.
pub fn is_group_frame(payload: &Value) -> bool {
    payload
        .as_object()
        .is_some_and(|object| object.contains_key(GROUP_KEY))
}

/// A parsed request frame: the raw op name, the echoed id and the params object.
#[derive(Clone, Debug, PartialEq)]
pub struct RawRequest {
    /// The requested op, before the op table is consulted.
    pub op: String,
    /// The caller's id, echoed in the answer; `0` when absent.
    pub id: u64,
    /// The params object; `{}` when absent.
    pub params: Value,
}

/// Why a frame could not be parsed; carries what can be echoed in the failure envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestError {
    /// The op name that could be read, or `""`.
    pub op: String,
    /// The id that could be read, or `0`.
    pub id: u64,
    /// The operator-facing sentence.
    pub message: String,
}

/// Parse one request payload. The group object, op, id and params are checked strictly; extra
/// keys are ignored.
pub fn parse_request(payload: &Value) -> Result<RawRequest, RequestError> {
    let Some(group) = payload.get(GROUP_KEY) else {
        return Err(RequestError {
            op: String::new(),
            id: 0,
            message: "the payload carries no group object".to_owned(),
        });
    };
    let Some(object) = group.as_object() else {
        return Err(RequestError {
            op: String::new(),
            id: 0,
            message: "the group member must be an object".to_owned(),
        });
    };
    let op_echo = object
        .get("op")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let id = match object.get("id") {
        None => 0,
        Some(value) => match value.as_u64() {
            Some(id) => id,
            None => {
                return Err(RequestError {
                    op: op_echo,
                    id: 0,
                    message: "`id` must be an unsigned integer".to_owned(),
                })
            }
        },
    };
    let op = match object.get("op").and_then(Value::as_str) {
        Some(op) if !op.trim().is_empty() => op.to_owned(),
        _ => {
            return Err(RequestError {
                op: op_echo,
                id,
                message: "`op` must be a non-empty string".to_owned(),
            })
        }
    };
    if op.chars().count() > MAX_OP_CHARS {
        return Err(RequestError {
            op: op.chars().take(MAX_OP_CHARS).collect(),
            id,
            message: format!("`op` must be at most {MAX_OP_CHARS} characters"),
        });
    }
    let params = match object.get("params") {
        None => Value::Object(Map::new()),
        Some(value) if value.is_object() => value.clone(),
        Some(_) => {
            return Err(RequestError {
                op,
                id,
                message: "`params` must be an object".to_owned(),
            })
        }
    };
    Ok(RawRequest { op, id, params })
}

/// Build a request payload `{"group":{"op":op,"params":params,"id":id}}`.
pub fn request(op: &str, params: Value, id: u64) -> Value {
    let params = if params.is_object() {
        params
    } else {
        Value::Object(Map::new())
    };
    json!({ GROUP_KEY: { "op": op, "params": params, "id": id } })
}

/// Build a success answer payload.
pub fn success(op: &str, id: u64, result: Value) -> Value {
    json!({ GROUP_KEY: { "ok": true, "op": op, "id": id, "result": result } })
}

/// Build a failure answer payload.
pub fn failure(op: &str, id: u64, code: &str, message: impl Into<String>) -> Value {
    json!({
        GROUP_KEY: {
            "ok": false,
            "op": op,
            "id": id,
            "error": { "code": code, "message": message.into() },
        }
    })
}

/// The `(status, code)` of a response payload, for tests and proxies.
pub fn outcome(answer: &Value) -> (bool, String) {
    let group = &answer[GROUP_KEY];
    let ok = group["ok"].as_bool().unwrap_or(false);
    let code = if ok {
        String::new()
    } else {
        group["error"]["code"].as_str().unwrap_or("").to_owned()
    };
    (ok, code)
}
