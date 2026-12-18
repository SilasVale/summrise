//! Hostless group mesh wire protocol, invite token/URI codec and bounded blob codecs.
//!
//! Hostless RPC rides the existing pinned mesh channel in its **own** top-level namespace:
//! `{"hostless":{"op":"...","params":{...},"id":<u64>}}` answered by
//! `{"hostless":{"ok":true,"op":"...","id":<u64>,"result":...}}` or
//! `{"hostless":{"ok":false,"op":"...","id":<u64>,"error":{"code","message"}}}`.
//! It is disjoint from the legacy host-mode `{"group":...}` namespace, so the 2.2.0 host bridge
//! and its `group_disabled` answer stay untouched until migration.
//!
//! Invite links and offline exchange blobs are unsigned carriers: the group id and the signed
//! genesis/fence chain are always the truth, and hints are only bootstrap peer ids/addresses.

use base64::Engine as _;
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::group::fence::{canonical_json, encode_hex, sign_domain, verify_domain};

use super::HostlessError;

/// Top-level payload member of a hostless mesh frame.
pub const HOSTLESS_KEY: &str = "hostless";

// ── Mesh ops (membership/transport; slice 2) ────────────────────────────────────────────────
/// Presence probe: cheap, member-only; returns canonical head summary.
pub const OP_PING: &str = "ping";
/// Anti-entropy round: exchange record id sets and return missing records.
pub const OP_SYNC: &str = "sync";
/// Push records a peer reported missing (or a fresh local record best-effort).
pub const OP_PUSH: &str = "push";
/// Pre-membership read RPC: exchange the chain/invite data needed to join (invite code required).
pub const OP_JOIN_FETCH: &str = "join.fetch";
/// Pre-membership write RPC: submit a joiner-signed `member.add` referencing a live invite.
pub const OP_JOIN_SUBMIT: &str = "join.submit";
/// Pre-membership admin RPC: an admin witnesses the invite code for a specific joiner device.
pub const OP_JOIN_WITNESS: &str = "join.witness";
/// Deliver a fence proposal / assembled signature copy.
pub const OP_PROPOSE: &str = "propose";
/// Withdraw a pending proposal (removes non-canonical copies).
pub const OP_WITHDRAW: &str = "withdraw";
/// Target-local decline of a promotion request.
pub const OP_DECLINE: &str = "decline";
/// Reserved direct-MCP op: dispatched to the slice-3 installed [`super::HostlessMcpHook`].
pub const OP_MCP_CALL: &str = "mcp.call";
/// Group-scope audit fanout op: dispatched to the slice-3 installed [`super::HostlessAuditHook`].
pub const OP_AUDIT_READ: &str = "audit.read";

/// Every op this module answers itself (for diagnostics/tests).
pub const MEMBERSHIP_OPS: &[&str] = &[
    OP_PING,
    OP_SYNC,
    OP_PUSH,
    OP_JOIN_FETCH,
    OP_JOIN_WITNESS,
    OP_JOIN_SUBMIT,
    OP_PROPOSE,
    OP_WITHDRAW,
    OP_DECLINE,
];

// ── Budgets and bounds ──────────────────────────────────────────────────────────────────────
/// Maximum vector length for a `have`/`missing` id list in one sync frame.
pub const MAX_SYNC_IDS: usize = 8192;
/// At most this many records (fences+ops) per sync/fetch response or push request.
pub const MAX_SYNC_RECORDS: usize = 256;
/// Maximum serialized bytes of records returned by one sync response.
pub const MAX_SYNC_PAYLOAD_BYTES: usize = 600 * 1024;
/// Maximum serialized bytes of records accepted in one push request.
pub const MAX_PUSH_PAYLOAD_BYTES: usize = 600 * 1024;
/// Maximum number of fence copies retained locally (all ids, all signer copies).
pub const MAX_STORED_FENCES: usize = 512;
/// Maximum number of operation records retained locally.
pub const MAX_STORED_OPS: usize = 1024;
/// Maximum copies of one fence id kept locally (mailbox assembly).
pub const MAX_COPIES_PER_FENCE: usize = 8;
/// Maximum bootstrap peer hints carried in node config / invite.
pub const MAX_HINTS: usize = 8;
/// Maximum direct addresses per peer hint.
pub const MAX_ADDRESSES_PER_PEER: usize = 8;
/// Maximum length of one address/broker hint string.
pub const MAX_HINT_TEXT_CHARS: usize = 256;
/// Maximum invite link bytes accepted by the join handler.
pub const MAX_INVITE_URI_BYTES: usize = 4096;
/// Maximum offline blob bytes (proposal/recovery) accepted.
pub const MAX_BLOB_BYTES: usize = 1024 * 1024;
/// Maximum members carried in a hint list from a peer (bounds work).
pub const MAX_PEER_RESULTS: usize = 32;

/// Presence is "online" when this machine observed the peer within this window.
pub const PRESENCE_WINDOW_MS: u64 = 45_000;
/// Background probe cadence (never 1 Hz; bounded).
pub const PRESENCE_INTERVAL_MS: u64 = 15_000;
/// Background anti-entropy cadence.
pub const SYNC_INTERVAL_MS: u64 = 20_000;
/// Local state is "fresh" when a peer sync succeeded within this window.
pub const STALE_WINDOW_MS: u64 = 60_000;
/// A pending fence proposal expires (page/TTL only; chain validity is slice-1's).
pub const PROPOSAL_TTL_MS: u64 = 24 * 60 * 60 * 1000;

/// One `ping` budget (presence probe).
pub const PING_BUDGET_MS: u64 = 2_000;
/// One sync round budget.
pub const SYNC_BUDGET_MS: u64 = 8_000;
/// One push budget.
pub const PUSH_BUDGET_MS: u64 = 8_000;
/// One propose/withdraw/decline budget.
pub const PROPOSE_BUDGET_MS: u64 = 8_000;
/// One `join.fetch`/`join.submit` budget.
pub const JOIN_BUDGET_MS: u64 = 10_000;
/// Overall bound of one page-initiated `POST /api/group/sync` round.
pub const SYNC_PAGE_MAX_WAIT_MS: u64 = 3_000;

/// Per-peer rate limits (requests per 60 s window). Pre-membership ops are tight; the join
/// handlers additionally cap attempts per invite.
pub const RATE_PING_PER_MIN: u32 = 120;
pub const RATE_SYNC_PER_MIN: u32 = 60;
pub const RATE_PUSH_PER_MIN: u32 = 120;
pub const RATE_JOIN_FETCH_PER_MIN: u32 = 10;
pub const RATE_JOIN_SUBMIT_PER_MIN: u32 = 10;
pub const RATE_PROPOSE_PER_MIN: u32 = 120;
pub const RATE_WITHDRAW_PER_MIN: u32 = 60;
pub const RATE_DECLINE_PER_MIN: u32 = 60;
/// Per-invite join.fetch attempt cap per minute (in addition to per-peer).
pub const RATE_JOIN_FETCH_PER_INVITE_PER_MIN: u32 = 20;

/// Invite code hex length (128-bit).
pub const INVITE_CODE_HEX_LEN: usize = 32;

/// Current unix time in milliseconds, never negative.
pub fn now_ms() -> u64 {
    crate::http::now_ms().max(0) as u64
}

// ── Envelopes ──────────────────────────────────────────────────────────────────────────────

/// One parsed hostless request frame.
#[derive(Clone, Debug)]
pub struct HostlessRequest {
    pub op: String,
    pub params: Value,
    pub id: u64,
}

/// The request envelope for one hostless op.
pub fn request_envelope(op: &str, params: Value, id: u64) -> Value {
    json!({ HOSTLESS_KEY: { "op": op, "params": params, "id": id } })
}

/// The response envelope for a successful op.
pub fn success_envelope(op: &str, id: u64, result: Value) -> Value {
    json!({ HOSTLESS_KEY: { "ok": true, "op": op, "id": id, "result": result } })
}

/// The closed response envelope for a refused op.
pub fn error_envelope(op: &str, id: u64, code: &str, message: &str) -> Value {
    json!({
        HOSTLESS_KEY: {
            "ok": false,
            "op": op,
            "id": id,
            "error": { "code": code, "message": message }
        }
    })
}

/// The closed response envelope for a [`HostlessError`], carrying its code, message and optional
/// retry hint.
pub fn error_envelope_for(op: &str, id: u64, error: &HostlessError) -> Value {
    let mut body = json!({
        HOSTLESS_KEY: {
            "ok": false,
            "op": op,
            "id": id,
            "error": { "code": error.code, "message": error.message }
        }
    });
    if let Some(retry_after_ms) = error.retry_after_ms {
        if let Some(inner) = body
            .get_mut(HOSTLESS_KEY)
            .and_then(|value| value.get_mut("error"))
            .and_then(Value::as_object_mut)
        {
            inner.insert("retry_after_ms".to_owned(), json!(retry_after_ms));
        }
    }
    body
}

/// Whether a payload claims the hostless namespace (any top-level `"hostless"` key).
///
/// Like the legacy group namespace, the key decides, never the value: a malformed or mixed
/// payload is still intercepted here and never reaches MCP/stream admission.
pub fn is_hostless_payload(payload: &Value) -> bool {
    payload.get(HOSTLESS_KEY).is_some()
}

/// The op/id a malformed frame still names, for a correlated error answer.
pub fn frame_meta(payload: &Value) -> (String, u64) {
    let hostless = payload.get(HOSTLESS_KEY);
    let op = hostless
        .and_then(|value| value.get("op"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let id = hostless
        .and_then(|value| value.get("id"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    (op, id)
}

/// Parse one hostless request frame. The namespace claims only a payload whose single top-level
/// member is `hostless`; anything mixed with another member is refused.
pub fn parse_request(payload: &Value) -> Result<HostlessRequest, HostlessError> {
    let Some(object) = payload.as_object() else {
        return Err(HostlessError::new(
            "invalid_request",
            "a hostless frame is a JSON object",
        ));
    };
    if object.len() != 1 || !object.contains_key(HOSTLESS_KEY) {
        return Err(HostlessError::new(
            "invalid_request",
            "a hostless frame carries only the hostless object",
        ));
    }
    let Some(inner) = payload.get(HOSTLESS_KEY).and_then(Value::as_object) else {
        return Err(HostlessError::new(
            "invalid_request",
            "the hostless member must be an object",
        ));
    };
    let Some(op) = inner.get("op").and_then(Value::as_str) else {
        return Err(HostlessError::new(
            "invalid_request",
            "the hostless request needs a string `op`",
        ));
    };
    if op.is_empty() || op.len() > 64 {
        return Err(HostlessError::new(
            "invalid_request",
            "the hostless op name is malformed",
        ));
    }
    let Some(id) = inner.get("id").and_then(Value::as_u64) else {
        return Err(HostlessError::new(
            "invalid_request",
            "the hostless request needs an integer `id`",
        ));
    };
    let params = match inner.get("params") {
        None | Some(Value::Null) => json!({}),
        Some(value @ Value::Object(_)) => value.clone(),
        Some(_) => {
            return Err(HostlessError::new(
                "invalid_request",
                "the hostless `params` must be an object",
            ))
        }
    };
    Ok(HostlessRequest {
        op: op.to_owned(),
        params,
        id,
    })
}

/// Parse a hostless answer envelope into its `result` or closed error.
pub fn parse_answer(payload: &Value) -> Result<Value, HostlessError> {
    let Some(hostless) = payload.get(HOSTLESS_KEY).and_then(Value::as_object) else {
        return Err(HostlessError::new(
            "protocol_error",
            "the answer carried no hostless envelope",
        ));
    };
    match hostless.get("ok").and_then(Value::as_bool) {
        Some(true) => Ok(hostless.get("result").cloned().unwrap_or(Value::Null)),
        Some(false) => {
            let error = hostless.get("error");
            let code = error
                .and_then(|value| value.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("refused")
                .to_owned();
            let message = error
                .and_then(|value| value.get("message"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .unwrap_or("the peer refused the hostless request")
                .to_owned();
            Err(HostlessError::new(code, message))
        }
        None => Err(HostlessError::new(
            "protocol_error",
            "the hostless envelope carried no ok flag",
        )),
    }
}

// ── Bootstrap hints and invite tokens ───────────────────────────────────────────────────────

/// One unsigned bootstrap peer hint: a member peer id and optional direct addresses/broker.
/// Hints are never truth: the signed chain decides membership; the peer id is pinned by the mesh
/// handshake before anything is exchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerHint {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub addresses: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broker: Option<BrokerHint>,
}

/// An untrusted broker transport hint (URL + optional pin description).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrokerHint {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
}

/// Unsigned bootstrap hints carried by an invite link / status.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteHints {
    #[serde(default)]
    pub peers: Vec<PeerHint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broker: Option<BrokerHint>,
}

impl PeerHint {
    /// Validate and clamp one hint: 64-hex peer id, bounded address/broker text.
    pub fn sanitize(mut self) -> Option<Self> {
        if !is_hex_id(&self.id) {
            return None;
        }
        self.name = self.name.and_then(|name| {
            let trimmed = name.trim();
            (!trimmed.is_empty()
                && trimmed.chars().count() <= 64
                && !trimmed.chars().any(char::is_control))
            .then(|| trimmed.to_owned())
        });
        self.addresses.retain(|address| {
            let trimmed = address.trim();
            !trimmed.is_empty()
                && trimmed.chars().count() <= MAX_HINT_TEXT_CHARS
                && !trimmed.chars().any(char::is_control)
        });
        self.addresses.truncate(MAX_ADDRESSES_PER_PEER);
        self.broker = self.broker.and_then(BrokerHint::sanitize);
        Some(self)
    }
}

impl BrokerHint {
    /// Validate and clamp one broker hint.
    pub fn sanitize(mut self) -> Option<Self> {
        let url = self.url.trim().to_owned();
        if url.is_empty()
            || url.chars().count() > MAX_HINT_TEXT_CHARS
            || url.chars().any(char::is_control)
        {
            return None;
        }
        self.url = url;
        self.pin = self.pin.and_then(|pin| {
            let trimmed = pin.trim();
            (!trimmed.is_empty()
                && trimmed.chars().count() <= MAX_HINT_TEXT_CHARS
                && !trimmed.chars().any(char::is_control))
            .then(|| trimmed.to_owned())
        });
        Some(self)
    }
}

impl InviteHints {
    /// Validate and clamp a set of hints (bounded peers/addresses; drops invalid entries).
    pub fn sanitize(self) -> Self {
        let mut peers: Vec<PeerHint> = Vec::new();
        for hint in self.peers {
            let Some(hint) = hint.sanitize() else {
                continue;
            };
            if peers.iter().any(|existing| existing.id == hint.id) {
                continue;
            }
            peers.push(hint);
            if peers.len() >= MAX_HINTS {
                break;
            }
        }
        Self {
            peers,
            broker: self.broker.and_then(BrokerHint::sanitize),
        }
    }
}

/// A parsed invite link.
#[derive(Clone, Debug)]
pub struct ParsedInvite {
    pub group_id: String,
    pub invite_id: String,
    pub code: String,
    pub hints: InviteHints,
}

/// The URI prefix of a hostless invite link.
pub const INVITE_URI_PREFIX: &str = "summrise://join?";
/// A compact alternate invite token prefix (`summrise-invite:v1:<base64url(json)>`).
pub const INVITE_TOKEN_PREFIX: &str = "summrise-invite:v1:";

/// Build the operator-facing invite URI. Hints are unsigned bootstrap data; the link carries no
/// authority beyond the one-time code it names.
pub fn build_invite_uri(
    group_id: &str,
    invite_id: &str,
    code: &str,
    hints: &InviteHints,
) -> String {
    let encoded_hints = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(hints).unwrap_or_else(|_| b"{}".to_vec()));
    format!("{INVITE_URI_PREFIX}g={group_id}&i={invite_id}&c={code}&h={encoded_hints}")
}

/// Build the compact invite token form (same data as the URI).
pub fn build_invite_token(
    group_id: &str,
    invite_id: &str,
    code: &str,
    hints: &InviteHints,
) -> String {
    let body = json!({
        "g": group_id,
        "i": invite_id,
        "c": code,
        "h": hints,
    });
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&body).unwrap_or_default());
    format!("{INVITE_TOKEN_PREFIX}{encoded}")
}

/// Canonical 64-hex record id: exactly 32 lowercase hex bytes.
pub fn is_hex_id(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Canonical 128-bit invite code: 32 lowercase hex characters.
pub fn is_invite_code_hex(text: &str) -> bool {
    text.len() == INVITE_CODE_HEX_LEN
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// SHA-256 of an invite code string's bytes, lowercase hex (the replicated hash).
pub fn invite_hash(code: &str) -> String {
    sha256_hex_str(code.as_bytes())
}

/// SHA-256, lowercase hex (token hashes, digests, fingerprints).
pub fn sha256_hex_str(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(char::from_digit(u32::from(byte >> 4), 16).expect("nibble"));
        out.push(char::from_digit(u32::from(byte & 0x0f), 16).expect("nibble"));
    }
    out
}

fn hex_id(text: &str) -> bool {
    is_hex_id(text)
}

fn invite_code_ok(text: &str) -> bool {
    is_invite_code_hex(text)
}

/// Parse an invite link (URI or compact token). Pure decoding + shape checks; whether the invite
/// is live/valid is decided against group state by the join flow.
pub fn parse_invite_link(text: &str) -> Result<ParsedInvite, HostlessError> {
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_INVITE_URI_BYTES {
        return Err(HostlessError::new(
            "invalid_invite",
            "the invite link is empty or too long",
        ));
    }
    if let Some(rest) = text.strip_prefix(INVITE_TOKEN_PREFIX) {
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(rest.trim())
            .map_err(|_| {
                HostlessError::new("invalid_invite", "the invite token is not base64url")
            })?;
        if bytes.len() > MAX_INVITE_URI_BYTES {
            return Err(HostlessError::new(
                "invalid_invite",
                "the invite token is too large",
            ));
        }
        let body: Value = serde_json::from_slice(&bytes)
            .map_err(|_| HostlessError::new("invalid_invite", "the invite token is not JSON"))?;
        let object = body.as_object().ok_or_else(|| {
            HostlessError::new("invalid_invite", "the invite token must be an object")
        })?;
        let get = |key: &str| -> Result<String, HostlessError> {
            object
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| {
                    HostlessError::new("invalid_invite", format!("the invite token lacks `{key}`"))
                })
        };
        let group_id = get("g")?;
        let invite_id = get("i")?;
        let code = get("c")?;
        let hints: InviteHints = match object.get("h") {
            None | Some(Value::Null) => InviteHints::default(),
            Some(value) => serde_json::from_value(value.clone()).unwrap_or_default(),
        }
        .sanitize();
        return validate_parsed_invite(group_id, invite_id, code, hints);
    }
    let Some(rest) = text.strip_prefix(INVITE_URI_PREFIX) else {
        return Err(HostlessError::new(
            "invalid_invite",
            "the invite must be a summrise://join?... link or an invite code",
        ));
    };
    let mut group_id = None;
    let mut invite_id = None;
    let mut code = None;
    let mut hints = InviteHints::default();
    for pair in rest.split('&') {
        if pair.is_empty() {
            continue;
        }
        let Some((key, value)) = pair.split_once('=') else {
            return Err(HostlessError::new(
                "invalid_invite",
                "the invite link has a malformed parameter",
            ));
        };
        match key {
            "g" => group_id = Some(value.to_owned()),
            "i" => invite_id = Some(value.to_owned()),
            "c" => code = Some(value.to_owned()),
            "h" => {
                let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(value)
                    .map_err(|_| {
                        HostlessError::new("invalid_invite", "the invite hints are not base64url")
                    })?;
                if bytes.len() > MAX_INVITE_URI_BYTES {
                    return Err(HostlessError::new(
                        "invalid_invite",
                        "the invite hints are too large",
                    ));
                }
                hints = serde_json::from_slice::<InviteHints>(&bytes)
                    .map_err(|_| {
                        HostlessError::new("invalid_invite", "the invite hints are not JSON")
                    })?
                    .sanitize();
            }
            _ => {}
        }
    }
    let group_id = group_id.ok_or_else(|| {
        HostlessError::new("invalid_invite", "the invite link lacks the group id")
    })?;
    let invite_id = invite_id.ok_or_else(|| {
        HostlessError::new("invalid_invite", "the invite link lacks the invite id")
    })?;
    let code =
        code.ok_or_else(|| HostlessError::new("invalid_invite", "the invite link lacks the code"))?;
    validate_parsed_invite(group_id, invite_id, code, hints)
}

fn validate_parsed_invite(
    group_id: String,
    invite_id: String,
    code: String,
    hints: InviteHints,
) -> Result<ParsedInvite, HostlessError> {
    if !hex_id(&group_id) || !hex_id(&invite_id) {
        return Err(HostlessError::new(
            "invalid_invite",
            "the invite group/invite id is not 64-hex",
        ));
    }
    if !invite_code_ok(&code) {
        return Err(HostlessError::new(
            "invalid_invite",
            "the invite code is not 32 lowercase hex characters",
        ));
    }
    Ok(ParsedInvite {
        group_id,
        invite_id,
        code,
        hints,
    })
}

/// Parse an invite code on its own (the operator may paste the code with explicit group/invite).
pub fn parse_invite_code(text: &str) -> Result<String, HostlessError> {
    let text = text.trim();
    if invite_code_ok(text) {
        Ok(text.to_owned())
    } else {
        Err(HostlessError::new(
            "invalid_code",
            "the invite code is 32 lowercase hex characters",
        ))
    }
}

// ── Offline blob codec (proposal / recovery exchange; page only carries the string) ─────────

/// Encode one JSON envelope as a base64url blob.
pub fn encode_blob(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_else(|_| b"null".to_vec());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Decode one base64url JSON blob, bounded before parsing.
pub fn decode_blob(text: &str) -> Result<Value, HostlessError> {
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_BLOB_BYTES.saturating_mul(2) {
        return Err(HostlessError::new(
            "invalid_blob",
            "the blob is empty or too large",
        ));
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text)
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(text))
        .map_err(|_| HostlessError::new("invalid_blob", "the blob is not base64"))?;
    if bytes.len() > MAX_BLOB_BYTES {
        return Err(HostlessError::new("invalid_blob", "the blob is too large"));
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| HostlessError::new("invalid_blob", "the blob is not JSON"))
}

/// Parse the body of `POST /api/group/join`: either an invite link/token or explicit
/// `{group_id, invite_id, code, hints}`. A host address is refused by name (retired).
pub fn parse_join_fields(body: &Value) -> Result<ParsedInvite, HostlessError> {
    let Some(object) = body.as_object() else {
        return Err(HostlessError::new(
            "invalid_request",
            "the join body must be a JSON object",
        ));
    };
    // A host address is explicitly retired: there is no group host to dial.
    if object.contains_key("host") || object.contains_key("host_peer_id") {
        return Err(HostlessError::new(
            "host_address_retired",
            "there is no group host: paste the invite link from an admin instead of a host address",
        ));
    }
    let link = object
        .get("invite")
        .or_else(|| object.get("invite_uri"))
        .or_else(|| object.get("invite_token"))
        .and_then(Value::as_str);
    if let Some(link) = link {
        let parsed = parse_invite_link(link)?;
        // Explicit hints in the body (if any) are merged behind the link's own hints.
        let extra = parse_hints_field(object.get("hints"))?;
        return Ok(ParsedInvite {
            group_id: parsed.group_id,
            invite_id: parsed.invite_id,
            code: parsed.code,
            hints: merge_hints(parsed.hints, extra),
        });
    }
    let code = object.get("code").and_then(Value::as_str).ok_or_else(|| {
        HostlessError::new("invalid_request", "the join body needs `invite` or `code`")
    })?;
    let code = parse_invite_code(code)?;
    let group_id = object
        .get("group_id")
        .and_then(Value::as_str)
        .ok_or_else(|| HostlessError::new("invalid_request", "the join body needs `group_id`"))?;
    let invite_id = object
        .get("invite_id")
        .and_then(Value::as_str)
        .ok_or_else(|| HostlessError::new("invalid_request", "the join body needs `invite_id`"))?;
    if !hex_id(group_id) || !hex_id(invite_id) {
        return Err(HostlessError::new(
            "invalid_request",
            "group_id and invite_id are 64-hex record ids",
        ));
    }
    let hints = parse_hints_field(object.get("hints"))?;
    Ok(ParsedInvite {
        group_id: group_id.to_owned(),
        invite_id: invite_id.to_owned(),
        code,
        hints: hints.sanitize(),
    })
}

fn parse_hints_field(value: Option<&Value>) -> Result<InviteHints, HostlessError> {
    match value {
        None | Some(Value::Null) => Ok(InviteHints::default()),
        Some(value) => serde_json::from_value::<InviteHints>(value.clone())
            .map_err(|_| HostlessError::new("invalid_request", "the join hints are malformed")),
    }
}

fn merge_hints(primary: InviteHints, extra: InviteHints) -> InviteHints {
    let mut peers = primary.peers;
    for hint in extra.peers {
        if !peers.iter().any(|existing| existing.id == hint.id) {
            peers.push(hint);
        }
    }
    InviteHints {
        peers,
        broker: primary.broker.or(extra.broker),
    }
    .sanitize()
}

/// One id-list request/response bound: refuse an oversized list before doing work.
pub fn check_id_list_len(list: &[String]) -> Result<(), HostlessError> {
    if list.len() > MAX_SYNC_IDS {
        return Err(HostlessError::new(
            "payload_too_large",
            "the sync id list exceeds the bounded size",
        ));
    }
    Ok(())
}

// ── Signed read-only sync proof ─────────────────────────────────────────────────────────────

/// Domain tag for a removed/left device's signed read-only sync request (P6: a non-member must
/// prove it is the device it claims to be before learning its own removal; the mesh channel already
/// pins the peer id, this binds the request to the group and a fresh timestamp/nonce).
pub const DOMAIN_SYNC_PROOF: &str = "summrise-hostless-sync-v1";

/// Canonical payload signed by a read-only sync requester.
pub fn sync_proof_payload(
    group_id: &str,
    genesis: &str,
    ts_ms: u64,
    nonce: &str,
) -> Result<Vec<u8>, HostlessError> {
    canonical_json(&json!({
        "v": 1,
        "kind": "hostless_sync_proof",
        "group_id": group_id,
        "genesis": genesis,
        "ts_ms": ts_ms,
        "nonce": nonce,
    }))
    .map_err(|error| HostlessError::internal(error))
}

/// Build a signed read-only sync proof for `key` (the requesting device's own key).
pub fn sign_sync_proof(
    key: &SigningKey,
    group_id: &str,
    genesis: &str,
    ts_ms: u64,
    nonce: &str,
) -> Result<Value, HostlessError> {
    let payload = sync_proof_payload(group_id, genesis, ts_ms, nonce)?;
    let device = encode_hex(&key.verifying_key().to_bytes());
    let sig = sign_domain(key, DOMAIN_SYNC_PROOF, &payload);
    Ok(json!({
        "device": device,
        "ts_ms": ts_ms,
        "nonce": nonce,
        "sig": sig,
    }))
}

/// Verify a read-only sync proof against the group/genesis and local clock. Returns the signing
/// device id on success; the caller must still compare it with the mesh-authenticated peer id.
pub fn verify_sync_proof(
    proof: &Value,
    group_id: &str,
    genesis: &str,
    now_ms: u64,
) -> Result<String, HostlessError> {
    let device = proof.get("device").and_then(Value::as_str).unwrap_or("");
    let ts_ms = proof.get("ts_ms").and_then(Value::as_u64).unwrap_or(0);
    let nonce = proof.get("nonce").and_then(Value::as_str).unwrap_or("");
    let sig = proof.get("sig").and_then(Value::as_str).unwrap_or("");
    if !is_hex_id(device) || !is_hex_id(nonce) || sig.is_empty() {
        return Err(HostlessError::new(
            "invalid_request",
            "the sync proof is malformed",
        ));
    }
    if ts_ms == 0 || now_ms.abs_diff(ts_ms) > 300_000 {
        return Err(HostlessError::new(
            "invalid_request",
            "the sync proof timestamp is outside the accepted clock window",
        ));
    }
    let payload = sync_proof_payload(group_id, genesis, ts_ms, nonce)?;
    if !verify_domain(device, sig, DOMAIN_SYNC_PROOF, &payload) {
        return Err(HostlessError::new(
            "invalid_request",
            "the sync proof signature does not verify",
        ));
    }
    Ok(device.to_owned())
}

/// Parse hints carried in a ping/sync/fetch response (either a bare peer array or an InviteHints
/// object). Returns sanitized hints; malformed entries are dropped, never trusted.
pub fn parse_hints_value(value: Option<&Value>) -> InviteHints {
    let Some(value) = value else {
        return InviteHints::default();
    };
    if value.is_array() {
        return InviteHints {
            peers: serde_json::from_value::<Vec<PeerHint>>(value.clone()).unwrap_or_default(),
            broker: None,
        }
        .sanitize();
    }
    serde_json::from_value::<InviteHints>(value.clone())
        .unwrap_or_default()
        .sanitize()
}
