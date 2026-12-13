//! The wire between a console and a device: the frame a console sends, and the answer it gets back.
//!
//! **ONE TYPE PER FIELD, AND BOTH SIDES READ IT.** The device parses [`Frame`]; the console builds it
//! and parses [`Answer`]. A field renamed here is a field renamed on both sides, and a golden fixture
//! (see `tests/`) fails before a build can ship a wire only one side understands.
//!
//! The frame is `{"id", "mcp"|...}`, and the answer is `{"id", "result"|"error", "journal_seq"?}`.
//! Optional members are omitted, not sent as `null`: a `null` is a value a reader cannot tell from a
//! field it has not learned yet.

use std::collections::HashSet;
use std::fmt;

use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

pub use summrise_core::grant::GrantEnvelope;

pub mod directory;

pub mod service;

pub mod enrollment;

pub mod resolve;

pub mod principal;

pub mod route;

pub mod subkey;

pub mod revocations;

pub use enrollment::{
    Enrollment, EnrollmentEnvelope, EnrollmentError, EnrollmentV1, ENROLLMENT_VERSION,
};

pub use resolve::{
    Resolution, ResolveHolder, ResolveReply, ResolveRequest, ResolveRequestV1, ResolveWireError,
    MAX_RESOLVE_HOLDERS, RESOLVE_VERSION,
};

pub use principal::{
    canonical_json, AssertionEnvelope, Audience, AuthorityCredential, HolderProof, Policy,
    PrincipalAssertion, PrincipalCredential, PrincipalWireError, ProofEnvelope, Role,
    ASSERTION_VERSION, MAX_ASSERTION_TTL_MS, MAX_CREDENTIAL_BYTES, MAX_SERVICES, PROOF_VERSION,
};

pub use route::{
    CandidateKind, RouteCandidate, RouteError, RouteGrantEnvelope, RouteGrantV1,
    MAX_ROUTE_CANDIDATES, MAX_ROUTE_TTL_MS, ROUTE_VERSION,
};

pub use subkey::{sign_subkey, SubkeyCertificate, SubkeyError, MAX_SUBKEY_CERT_AGE_MS};

pub use revocations::{
    PeerRevocationsV1, RevocationsError, MAX_REVOKED_PEERS, REVOCATIONS_VERSION,
};

pub use directory::{
    DirectoryError, DirectoryQuery, DirectoryRegistration, DirectoryResolution, DIRECTORY_VERSION,
    MAX_DIRECTORY_CANDIDATES,
};

pub use service::{
    ServiceName, ServiceNameError, ServiceRef, ServiceRegistration, ServiceUri, ServiceUriError,
    UriScheme, MAX_SERVICES_PER_REGISTRATION, MAX_SERVICE_NAME_LEN, SERVICE_REF_VERSION,
    SERVICE_REGISTRATION_VERSION,
};

/// The frame a remote transport carries from a console to a device.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Frame {
    /// The sender's correlation id, echoed in the answer.
    pub id: u64,
    /// The JSON-RPC request itself, forwarded to the MCP handler unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp: Option<Value>,
    /// "Keep sending this session's output until I say stop."
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscribe: Option<Subscribe>,
    /// "Also push this device's own events from this sequence."
    #[serde(skip_serializing_if = "Option::is_none")]
    pub events: Option<EventsSubscribe>,
    /// "Stop the subscription with this id."
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsubscribe: Option<Unsubscribe>,
    /// The grant the sender says authorizes the request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grant: Option<GrantEnvelope>,
    /// The console's permanent-token scope, when the frame carries one instead of a grant.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<TokenScope>,
    /// The portable principal credential, when the caller carries one instead of a grant or token.
    ///
    /// Additive: an old device ignores the member, and this build ignores it when verification is
    /// off. At most one of `principal`, `grant` and `token` may be present on one frame.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub principal: Option<PrincipalCredential>,
    /// The `trace.call` the console minted for this exchange.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace: Option<String>,
    /// A signed current-epoch fact. A control-only frame carries no call and writes no answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub control: Option<ControlStateV1>,
    /// One call the entry door makes to the control plane over this same channel.
    ///
    /// Additive and optional: an old console ignores the member (and an old device never sends
    /// one), and the entry door is off by default. The answer comes back as
    /// `{"id": <same id>, "entry_reply": {...}}`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<EntryCall>,
    /// A signed peer-revocation snapshot. A control-only frame carries no call and writes no
    /// answer; a frame with two control members is dropped whole by the device.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revocations: Option<PeerRevocationsV1>,
    /// One frame of the multi-frame answer to a [`ENTRY_OP_STREAM_REQUEST`] call.
    ///
    /// Additive and optional like `entry`: an old peer ignores the member. The frames of one
    /// stream share the call's frame id, and the stream's end is an `end`/`error` member, never
    /// this member's absence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry_stream: Option<EntryStreamFrame>,
    /// One upstream frame of a stream the entry door opened, on the same frame id as the
    /// downstream [`Frame::entry_stream`] frames.
    ///
    /// Additive and optional like `entry`; the closed meaning of `body` is the receiver's
    /// pass, not this frame's shape.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry_stream_up: Option<EntryStreamUp>,
}

impl Frame {
    /// A plain call's frame.
    pub fn call(id: u64, mcp: Value) -> Self {
        Self {
            id,
            mcp: Some(mcp),
            subscribe: None,
            events: None,
            unsubscribe: None,
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        }
    }

    /// A subscription to this device's own events, from `from_seq` (0 replays what is retained).
    pub fn events(id: u64, from_seq: u64) -> Self {
        Self {
            id,
            mcp: None,
            subscribe: None,
            events: Some(EventsSubscribe { from_seq }),
            unsubscribe: None,
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        }
    }

    /// A subscription to a terminal session, and the `terminal.read` that authorizes it.
    pub fn follow(id: u64, terminal_read: Value, session_id: String, from: u64) -> Self {
        Self {
            id,
            mcp: Some(terminal_read),
            subscribe: Some(Subscribe { session_id, from }),
            events: None,
            unsubscribe: None,
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        }
    }

    /// The end of the subscription whose frame id was `sub`.
    pub fn unsubscribe(id: u64, sub: u64) -> Self {
        Self {
            id,
            mcp: None,
            subscribe: None,
            events: None,
            unsubscribe: Some(Unsubscribe { sub }),
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        }
    }

    /// One call the entry door makes to the control plane over this channel.
    pub fn entry(id: u64, call: EntryCall) -> Self {
        Self {
            id,
            mcp: None,
            subscribe: None,
            events: None,
            unsubscribe: None,
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: Some(call),
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        }
    }

    /// One frame of the multi-frame answer to a [`ENTRY_OP_STREAM_REQUEST`] call.
    pub fn entry_stream(id: u64, frame: EntryStreamFrame) -> Self {
        Self {
            id,
            mcp: None,
            subscribe: None,
            events: None,
            unsubscribe: None,
            grant: None,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: Some(frame),
            entry_stream_up: None,
        }
    }
}

/// The version of the entry call this build writes and reads.
pub const ENTRY_CALL_VERSION: u8 = 1;

/// The exchange operation: redeem an operator token or login code for an assertion.
pub const ENTRY_OP_EXCHANGE: &str = "auth.exchange";

/// The refresh operation: rotate a refresh credential into a fresh assertion.
pub const ENTRY_OP_REFRESH: &str = "auth.refresh";

/// The http request operation: carry one inner `entry.request.v1` page request.
pub const ENTRY_OP_HTTP_REQUEST: &str = "http.request";

/// The route grant operation: ask the control plane for one signed route to a target device.
///
/// The literal is dotted like its siblings (`auth.exchange`, `http.request`): the first segment
/// names the door family, the second the act. No underscore spelling exists anywhere in the entry
/// vocabulary, and this slice introduces none.
pub const ENTRY_OP_ROUTE_GRANT: &str = "route.grant";

/// The stream request operation: carry one inner `entry.request.v1` page request whose answer
/// arrives as a multi-frame [`EntryStreamFrame`] stream on the same frame id.
pub const ENTRY_OP_STREAM_REQUEST: &str = "stream.request";

/// The largest entry body one call may carry, before any allocation of its text.
pub const MAX_ENTRY_BODY_BYTES: usize = 64 * 1024;

/// The largest http entry request body one call may carry, as serialized inner text.
pub const MAX_ENTRY_HTTP_BODY_BYTES: usize = 8 * 1024 * 1024;

/// The largest http entry reply body one reply may carry, as serialized inner text.
pub const MAX_ENTRY_HTTP_REPLY_BYTES: usize = 8 * 1024 * 1024;

/// The largest stream entry request body one call may carry, as serialized inner text.
///
/// Stream registration counts toward the device entry `MAX_IN_FLIGHT=16` cap whose truth
/// source is `device/device/src/console_entry.rs` (`MAX_IN_FLIGHT`); counting is enforced in
/// the device crate (delivery slice), and this crate defines no second numeric copy.
pub const MAX_ENTRY_STREAM_BODY_BYTES: usize = 2 * 1024 * 1024;

/// The largest one downstream stream frame may carry, measured as serialized text.
pub const MAX_ENTRY_STREAM_CHUNK_BYTES: usize = 2 * 1024 * 1024;

/// The largest one upstream stream frame may carry, measured as serialized text.
///
/// Same measure and value as [`MAX_ENTRY_STREAM_CHUNK_BYTES`] by ruling, but a distinct
/// constant: the upstream cap is its own semantic bound, not the downstream one's alias.
pub const MAX_ENTRY_STREAM_UP_BYTES: usize = 2 * 1024 * 1024;

/// One call the entry door makes to the control plane, carried on a [`Frame`].
///
/// This is the transport-neutral envelope: the entry never speaks the control plane's HTTP
/// itself, it asks over the device channel it already holds. The exchange and refresh
/// operations are bootstrap operations (see `c3-briefs.md` C3-3): a signed-in browser does
/// not need the control plane. The http operation carries an inner `entry.request.v1` body, and
/// the route operation carries an inner `entry.route.v1` ask (see
/// [`validate_route_grant_body`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryCall {
    /// The schema version; only [`ENTRY_CALL_VERSION`] is understood.
    pub v: u8,
    /// [`ENTRY_OP_EXCHANGE`], [`ENTRY_OP_REFRESH`], [`ENTRY_OP_HTTP_REQUEST`],
    /// [`ENTRY_OP_ROUTE_GRANT`] or [`ENTRY_OP_STREAM_REQUEST`].
    pub op: String,
    /// The operation's body, bounded by the per-operation limit for `op`.
    pub body: Value,
}

/// Why an entry call was refused before it reached an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryCallError {
    /// The version is not one this build knows.
    UnsupportedVersion,
    /// The operation is not one this build serves.
    UnknownOp,
    /// The body is not an object, exceeds its per-operation limit, or breaks that
    /// operation's inner closed shape.
    Malformed,
}

impl EntryCall {
    /// The operations this build serves.
    pub const OPS: [&'static str; 5] = [
        ENTRY_OP_EXCHANGE,
        ENTRY_OP_REFRESH,
        ENTRY_OP_HTTP_REQUEST,
        ENTRY_OP_ROUTE_GRANT,
        ENTRY_OP_STREAM_REQUEST,
    ];

    /// One call of a known operation.
    pub fn new(op: &str, body: Value) -> Self {
        Self {
            v: ENTRY_CALL_VERSION,
            op: op.to_owned(),
            body,
        }
    }

    /// Check the version, the operation and the bound before an operation reads the body.
    pub fn validate(&self) -> Result<(), EntryCallError> {
        if self.v != ENTRY_CALL_VERSION {
            return Err(EntryCallError::UnsupportedVersion);
        }
        if !Self::OPS.contains(&self.op.as_str()) {
            return Err(EntryCallError::UnknownOp);
        }
        let Some(object) = self.body.as_object() else {
            return Err(EntryCallError::Malformed);
        };
        let Some(max_body_bytes) = max_body_bytes(&self.op) else {
            return Err(EntryCallError::UnknownOp);
        };
        if serde_json::to_vec(object).map_or(true, |text| text.len() > max_body_bytes) {
            return Err(EntryCallError::Malformed);
        }
        if self.op == ENTRY_OP_HTTP_REQUEST {
            validate_http_request_body(object)?;
        }
        if self.op == ENTRY_OP_ROUTE_GRANT {
            validate_route_grant_body(object)?;
        }
        if self.op == ENTRY_OP_STREAM_REQUEST {
            validate_stream_request_body(object)?;
        }
        Ok(())
    }
}

fn max_body_bytes(op: &str) -> Option<usize> {
    match op {
        ENTRY_OP_EXCHANGE | ENTRY_OP_REFRESH | ENTRY_OP_ROUTE_GRANT => Some(MAX_ENTRY_BODY_BYTES),
        ENTRY_OP_HTTP_REQUEST => Some(MAX_ENTRY_HTTP_BODY_BYTES),
        ENTRY_OP_STREAM_REQUEST => Some(MAX_ENTRY_STREAM_BODY_BYTES),
        _ => None,
    }
}

fn validate_http_request_body(
    object: &serde_json::Map<String, Value>,
) -> Result<(), EntryCallError> {
    const FIELDS: [&str; 10] = [
        "schema",
        "method",
        "route",
        "path",
        "query",
        "headers",
        "body_b64",
        "assertion",
        "entry_device",
        "request_id",
    ];
    if object.len() != FIELDS.len() || FIELDS.iter().any(|field| !object.contains_key(*field)) {
        return Err(EntryCallError::Malformed);
    }
    let string = |name: &str| -> Result<&str, EntryCallError> {
        object
            .get(name)
            .and_then(Value::as_str)
            .ok_or(EntryCallError::Malformed)
    };
    if string("schema")? != "entry.request.v1" {
        return Err(EntryCallError::Malformed);
    }
    let method = string("method")?;
    if method.is_empty()
        || method.chars().count() > 16
        || !method
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(EntryCallError::Malformed);
    }
    if string("route")?.is_empty() {
        return Err(EntryCallError::Malformed);
    }
    let path = string("path")?;
    if path.is_empty() || !path.starts_with('/') || path.len() > 2048 {
        return Err(EntryCallError::Malformed);
    }
    match object.get("query") {
        Some(Value::Null) => {}
        Some(Value::String(query)) if query.len() <= 8192 => {}
        _ => return Err(EntryCallError::Malformed),
    }
    match object.get("body_b64") {
        Some(Value::Null) | Some(Value::String(_)) => {}
        _ => return Err(EntryCallError::Malformed),
    }
    let headers = object
        .get("headers")
        .and_then(Value::as_object)
        .ok_or(EntryCallError::Malformed)?;
    if headers.len() > 32
        || headers.iter().any(|(name, value)| {
            name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
                || !value.is_string()
        })
        || serde_json::to_vec(headers).map_or(true, |text| text.len() > 8192)
    {
        return Err(EntryCallError::Malformed);
    }
    if string("assertion")?.is_empty() {
        return Err(EntryCallError::Malformed);
    }
    if !is_lower_hex(string("entry_device")?, 64) {
        return Err(EntryCallError::Malformed);
    }
    if !is_lower_hex(string("request_id")?, 32) {
        return Err(EntryCallError::Malformed);
    }
    Ok(())
}

/// The closed inner shape of one [`ENTRY_OP_STREAM_REQUEST`] body: the http ten fields plus
/// an optional `cursor`.
///
/// ```text
/// { "schema": "entry.request.v1", "method": ..., "route": ..., "path": ..., "query": ...,
///   "headers": ..., "body_b64": ..., "assertion": ..., "entry_device": ..., "request_id": ...,
///   "cursor"?: <u64 payload byte offset> }
/// ```
///
/// The field set is exactly the http request's ten fields, or those ten plus `cursor`
/// (length 10 or 11, never another count and never any other extra field). `cursor`, when
/// present, is the payload byte offset the stream resumes from and must be a `u64`: a
/// string, a negative or fractional number, or `null` is malformed. Every other field takes
/// the http body's own type and bounds, copied field for field; long-stream semantics are
/// not this layer's business, and this check judges only the closed set and the bounds.
fn validate_stream_request_body(
    object: &serde_json::Map<String, Value>,
) -> Result<(), EntryCallError> {
    const FIELDS: [&str; 10] = [
        "schema",
        "method",
        "route",
        "path",
        "query",
        "headers",
        "body_b64",
        "assertion",
        "entry_device",
        "request_id",
    ];
    if !(object.len() == FIELDS.len() || object.len() == FIELDS.len() + 1)
        || FIELDS.iter().any(|field| !object.contains_key(*field))
        || (object.len() == FIELDS.len() + 1 && !object.contains_key("cursor"))
    {
        return Err(EntryCallError::Malformed);
    }
    if let Some(cursor) = object.get("cursor") {
        if cursor.as_u64().is_none() {
            return Err(EntryCallError::Malformed);
        }
    }
    let string = |name: &str| -> Result<&str, EntryCallError> {
        object
            .get(name)
            .and_then(Value::as_str)
            .ok_or(EntryCallError::Malformed)
    };
    if string("schema")? != "entry.request.v1" {
        return Err(EntryCallError::Malformed);
    }
    let method = string("method")?;
    if method.is_empty()
        || method.chars().count() > 16
        || !method
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(EntryCallError::Malformed);
    }
    if string("route")?.is_empty() {
        return Err(EntryCallError::Malformed);
    }
    let path = string("path")?;
    if path.is_empty() || !path.starts_with('/') || path.len() > 2048 {
        return Err(EntryCallError::Malformed);
    }
    match object.get("query") {
        Some(Value::Null) => {}
        Some(Value::String(query)) if query.len() <= 8192 => {}
        _ => return Err(EntryCallError::Malformed),
    }
    match object.get("body_b64") {
        Some(Value::Null) | Some(Value::String(_)) => {}
        _ => return Err(EntryCallError::Malformed),
    }
    let headers = object
        .get("headers")
        .and_then(Value::as_object)
        .ok_or(EntryCallError::Malformed)?;
    if headers.len() > 32
        || headers.iter().any(|(name, value)| {
            name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
                || !value.is_string()
        })
        || serde_json::to_vec(headers).map_or(true, |text| text.len() > 8192)
    {
        return Err(EntryCallError::Malformed);
    }
    if string("assertion")?.is_empty() {
        return Err(EntryCallError::Malformed);
    }
    if !is_lower_hex(string("entry_device")?, 64) {
        return Err(EntryCallError::Malformed);
    }
    if !is_lower_hex(string("request_id")?, 32) {
        return Err(EntryCallError::Malformed);
    }
    Ok(())
}

/// The closed inner shape of one [`ENTRY_OP_ROUTE_GRANT`] body: exactly five fields.
///
/// ```text
/// { "schema": "entry.route.v1", "service": <ServiceName>, "target": <64 hex> | null,
///   "assertion": <AssertionEnvelope>, "proof": <ProofEnvelope> }
/// ```
///
/// This is an *ask*, not a grant: the entry names the service it was asked for, the target when
/// the door already named one (`null` leaves resolution to the console, the `mcp.proxy` case),
/// and the caller's credential split into its two envelopes so the console can verify the holder
/// itself before it issues anything. Caller, workspace, epoch, the one-shot route id and the
/// candidates never travel in the body - they are the issuing door's verified facts, exactly as
/// `GrantInput` documents them on the console side. Signatures inside the envelopes are carried,
/// not checked: this crate is crypto-free, and verification is the issuer's pass.
///
/// A named target binds the proof: `proof.proof.target` must be `mcp:<target>`, the door
/// spelling the browser entry already verifies against. With no named target there is nothing
/// in the body to bind against, so only the proof's own shape is checked here and the binding is
/// the issuer's job once it has resolved the target. Every inner refusal collapses to
/// [`EntryCallError::Malformed`], the same closed answer the http inner shape gives.
fn validate_route_grant_body(
    object: &serde_json::Map<String, Value>,
) -> Result<(), EntryCallError> {
    const FIELDS: [&str; 5] = ["schema", "service", "target", "assertion", "proof"];
    if object.len() != FIELDS.len() || FIELDS.iter().any(|field| !object.contains_key(*field)) {
        return Err(EntryCallError::Malformed);
    }
    let string = |name: &str| -> Result<&str, EntryCallError> {
        object
            .get(name)
            .and_then(Value::as_str)
            .ok_or(EntryCallError::Malformed)
    };
    if string("schema")? != "entry.route.v1" {
        return Err(EntryCallError::Malformed);
    }
    if ServiceName::parse(string("service")?).is_err() {
        return Err(EntryCallError::Malformed);
    }
    let target = match object.get("target") {
        Some(Value::Null) => None,
        Some(Value::String(text)) if is_lower_hex(text, 64) => Some(text.as_str()),
        _ => return Err(EntryCallError::Malformed),
    };
    AssertionEnvelope::from_value(object.get("assertion").expect("closed set"))
        .map_err(|_| EntryCallError::Malformed)?;
    let proof = ProofEnvelope::from_value(object.get("proof").expect("closed set"))
        .map_err(|_| EntryCallError::Malformed)?;
    if let Some(target) = target {
        if proof.proof.target != format!("mcp:{target}") {
            return Err(EntryCallError::Malformed);
        }
    }
    Ok(())
}

/// The control plane's answer to one [`EntryCall`], correlated by the frame id.
///
/// On the wire it rides a frame of its own: `{"id": N, "entry_reply": {"v": 1, "ok": true, ...}}`.
/// A refusal carries a closed code in `body.error` and never the assertion, a credential or a path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryReply {
    /// The schema version; the same one the call carried.
    pub v: u8,
    /// Whether the operation succeeded.
    pub ok: bool,
    /// The operation's answer, or `{"error": <closed code>}`.
    pub body: Value,
}

impl EntryReply {
    /// A successful answer.
    pub fn ok(body: Value) -> Self {
        Self {
            v: ENTRY_CALL_VERSION,
            ok: true,
            body,
        }
    }

    /// A refusal that names one closed code.
    pub fn refused(code: &str) -> Self {
        Self {
            v: ENTRY_CALL_VERSION,
            ok: false,
            body: serde_json::json!({ "error": code }),
        }
    }
}

/// Which frame of a downstream stream this is. The wire words are the lowercase names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamKind {
    /// Payload bytes follow in `body_b64`.
    Chunk,
    /// The stream ended normally; no payload follows.
    End,
    /// The stream failed; `code` names the closed refusal.
    Error,
}

/// One frame of the multi-frame answer to a [`ENTRY_OP_STREAM_REQUEST`] call.
///
/// On the wire it rides a frame of its own: `{"id": N, "entry_stream": {"v": 1, ...}}`, where
/// `N` is the call's frame id. The shape is frozen and closed (`deny_unknown_fields`, no
/// status or header member): `chunk` carries `body_b64` and no `code`, `end` carries neither,
/// and `error` carries `code` and no `body_b64`; an absent member is absent on the wire, never
/// `null`. `seq` starts at 0 and increases per stream; this shape judges only one frame's
/// `seq` type and range, while ordering and duplicate refusal belong to the receiving
/// registry. An over-cap frame is refused as [`EntryCallError::Malformed`], the closed answer
/// no new error variant is minted for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryStreamFrame {
    /// The schema version; only [`ENTRY_CALL_VERSION`] is understood.
    pub v: u8,
    /// Which frame of the stream this is.
    pub kind: StreamKind,
    /// This frame's place in the stream: 0 for the first frame, then one per frame.
    pub seq: u64,
    /// The payload chunk, base64 as the http body spells it. Present on `chunk` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_b64: Option<String>,
    /// The closed refusal code. Present on `error` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl EntryStreamFrame {
    /// Check the version, the kind's field exclusion and the serialized cap (one frame only).
    pub fn validate(&self) -> Result<(), EntryCallError> {
        if self.v != ENTRY_CALL_VERSION {
            return Err(EntryCallError::Malformed);
        }
        let shape_ok = match self.kind {
            StreamKind::Chunk => self.body_b64.is_some() && self.code.is_none(),
            StreamKind::End => self.body_b64.is_none() && self.code.is_none(),
            StreamKind::Error => self.code.is_some() && self.body_b64.is_none(),
        };
        if !shape_ok {
            return Err(EntryCallError::Malformed);
        }
        if serde_json::to_vec(self).map_or(true, |text| text.len() > MAX_ENTRY_STREAM_CHUNK_BYTES) {
            return Err(EntryCallError::Malformed);
        }
        Ok(())
    }
}

/// One upstream frame of a stream: what the entry door says back on the stream's frame id.
///
/// On the wire it rides a frame of its own: `{"id": N, "entry_stream_up": {"v": 1, ...}}`.
/// `body` is the machine-readable message the receiver's closed set judges; this shape owns
/// only the version and its own serialized cap ([`MAX_ENTRY_STREAM_UP_BYTES`]), refused like
/// the downstream cap as [`EntryCallError::Malformed`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryStreamUp {
    /// The schema version; only [`ENTRY_CALL_VERSION`] is understood.
    pub v: u8,
    /// The upstream message, judged by the receiving slice's closed set.
    pub body: Value,
}

impl EntryStreamUp {
    /// Check the version and the serialized cap (this one frame only).
    pub fn validate(&self) -> Result<(), EntryCallError> {
        if self.v != ENTRY_CALL_VERSION {
            return Err(EntryCallError::Malformed);
        }
        if serde_json::to_vec(self).map_or(true, |text| text.len() > MAX_ENTRY_STREAM_UP_BYTES) {
            return Err(EntryCallError::Malformed);
        }
        Ok(())
    }
}

/// The one control-state shape this build understands.
pub const CONTROL_STATE_VERSION: u8 = 1;

/// Why a control-state body was refused. Closed set: no id, workspace or signature in a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlStateError {
    /// The body names a version this build does not know; it is refused whole.
    UnsupportedVersion,
    /// A required member is missing, malformed or of the wrong shape.
    Malformed,
}

impl std::fmt::Display for ControlStateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ControlStateError::UnsupportedVersion => {
                f.write_str("unsupported control state version")
            }
            ControlStateError::Malformed => f.write_str("malformed control state"),
        }
    }
}

impl std::error::Error for ControlStateError {}

fn member_u64(
    object: &serde_json::Map<String, Value>,
    name: &str,
) -> Result<u64, ControlStateError> {
    match object.get(name) {
        Some(Value::Number(number)) => number.as_u64().ok_or(ControlStateError::Malformed),
        _ => Err(ControlStateError::Malformed),
    }
}

/// `ControlState v1`: `{ "v": 1, "workspace", "grant_epoch", "issued_at_ms", "signature" }`.
///
/// Every field is validated on read, the same way [`EnrollmentV1`] is: a v1 body is never partially
/// decoded, and an unknown `v` is refused before any of it is believed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ControlStateV1 {
    /// The shape's version; always [`CONTROL_STATE_VERSION`] for a validated value.
    pub v: u8,
    /// The workspace this epoch belongs to, as 32 lowercase hex characters.
    pub workspace: String,
    /// The signer's current epoch for that workspace.
    pub grant_epoch: u64,
    /// When the console signed the fact, in Unix milliseconds.
    pub issued_at_ms: u64,
    /// The console grant key's Ed25519 signature, as 128 lowercase hex characters.
    pub signature: String,
}

impl ControlStateV1 {
    /// Build and validate a v1 fact.
    pub fn new(
        workspace: &str,
        grant_epoch: u64,
        issued_at_ms: u64,
        signature: &str,
    ) -> Result<Self, ControlStateError> {
        if !is_lower_hex(workspace, 32) || !is_lower_hex(signature, 128) {
            return Err(ControlStateError::Malformed);
        }
        Ok(Self {
            v: CONTROL_STATE_VERSION,
            workspace: workspace.to_owned(),
            grant_epoch,
            issued_at_ms,
            signature: signature.to_owned(),
        })
    }

    /// Read a body, re-applying every validation rule. A missing `v` is not v1; a present but
    /// unknown `v` is refused whole rather than decoded as the fields this build knows.
    pub fn from_value(value: &Value) -> Result<Self, ControlStateError> {
        let object = value.as_object().ok_or(ControlStateError::Malformed)?;
        let v = match object.get("v") {
            Some(Value::Number(number)) => number.as_u64().ok_or(ControlStateError::Malformed)?,
            _ => return Err(ControlStateError::Malformed),
        };
        if v != u64::from(CONTROL_STATE_VERSION) {
            return Err(ControlStateError::UnsupportedVersion);
        }
        Self::new(
            match object.get("workspace") {
                Some(Value::String(text)) => text,
                _ => return Err(ControlStateError::Malformed),
            },
            member_u64(object, "grant_epoch")?,
            member_u64(object, "issued_at_ms")?,
            match object.get("signature") {
                Some(Value::String(text)) => text,
                _ => return Err(ControlStateError::Malformed),
            },
        )
    }

    /// The exact bytes the console grant key signs: one field per line, no trailing newline.
    pub fn canonical_message(&self) -> String {
        format!(
            "control\n{}\n{}\n{}\n{}",
            self.v, self.workspace, self.grant_epoch, self.issued_at_ms
        )
    }
}

impl<'de> Deserialize<'de> for ControlStateV1 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// A subscription: which session to follow, and the byte offset to start from.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Subscribe {
    /// The terminal session id `terminal.create` returned.
    pub session_id: String,
    /// The byte offset the subscriber already has; 0 replays everything retained.
    #[serde(default)]
    pub from: u64,
}

/// Where a device-event subscription starts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventsSubscribe {
    /// The first sequence to deliver; 0 replays whatever the journal still retains.
    #[serde(default)]
    pub from_seq: u64,
}

/// The end of a subscription.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Unsubscribe {
    /// The id of the `subscribe` frame this ends.
    pub sub: u64,
}

/// The one TokenScope shape this build writes.
pub const TOKEN_SCOPE_VERSION: u8 = 1;

/// The ceiling on a `services` claim, shared with the device's service registration ceiling.
pub const MAX_TOKEN_SCOPE_SERVICES: usize = MAX_SERVICES_PER_REGISTRATION;

/// Why a token scope was refused. The set is closed and fieldless: no error names a workspace, a
/// device, a token or a service back to a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenScopeError {
    /// A version was present but is not [`TOKEN_SCOPE_VERSION`].
    UnsupportedVersion,
    /// A required member is missing, mistyped, out of range, or not a valid service name.
    Malformed,
}

impl fmt::Display for TokenScopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TokenScopeError::UnsupportedVersion => "unsupported token scope version",
            TokenScopeError::Malformed => "malformed token scope",
        })
    }
}

impl std::error::Error for TokenScopeError {}

/// The role claim on a v1 token scope. The wire names are the console's lowercase words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenRole {
    /// A read-only member; the device's service door refuses it.
    Member,
    /// A service caller without administrative rights.
    Operator,
    /// The workspace's administrator.
    Admin,
}

impl TokenRole {
    fn parse(text: &str) -> Result<Self, TokenScopeError> {
        match text {
            "member" => Ok(TokenRole::Member),
            "operator" => Ok(TokenRole::Operator),
            "admin" => Ok(TokenRole::Admin),
            _ => Err(TokenScopeError::Malformed),
        }
    }
}

/// Exactly `bytes` ASCII characters from `[0-9a-f]`.
fn is_lower_hex(value: &str, bytes: usize) -> bool {
    value.len() == bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn string_member<'a>(
    object: &'a Map<String, Value>,
    name: &str,
) -> Result<&'a str, TokenScopeError> {
    match object.get(name) {
        Some(Value::String(text)) => Ok(text),
        _ => Err(TokenScopeError::Malformed),
    }
}

fn hex_member<'a>(
    object: &'a Map<String, Value>,
    name: &str,
    bytes: usize,
) -> Result<&'a str, TokenScopeError> {
    let text = string_member(object, name)?;
    if is_lower_hex(text, bytes) {
        Ok(text)
    } else {
        Err(TokenScopeError::Malformed)
    }
}

fn u64_member(object: &Map<String, Value>, name: &str) -> Result<u64, TokenScopeError> {
    object
        .get(name)
        .and_then(Value::as_u64)
        .ok_or(TokenScopeError::Malformed)
}

fn bool_member(object: &Map<String, Value>, name: &str) -> Result<bool, TokenScopeError> {
    match object.get(name) {
        Some(Value::Bool(value)) => Ok(*value),
        _ => Err(TokenScopeError::Malformed),
    }
}

fn string_array_member(
    object: &Map<String, Value>,
    name: &str,
) -> Result<Vec<String>, TokenScopeError> {
    let array = match object.get(name) {
        Some(Value::Array(items)) => items,
        _ => return Err(TokenScopeError::Malformed),
    };
    array
        .iter()
        .map(|item| match item {
            Value::String(text) => Ok(text.clone()),
            _ => Err(TokenScopeError::Malformed),
        })
        .collect()
}

/// Validate a services claim: a bounded set of A3 service names. `None` means "no service-level
/// narrowing"; a present set default-denies anything it does not name and never widens `scopes`.
fn validate_services(names: Option<Vec<String>>) -> Result<Option<Vec<String>>, TokenScopeError> {
    let Some(names) = names else {
        return Ok(None);
    };
    if names.len() > MAX_TOKEN_SCOPE_SERVICES {
        return Err(TokenScopeError::Malformed);
    }
    let mut seen = HashSet::with_capacity(names.len());
    for name in &names {
        ServiceName::parse(name).map_err(|_| TokenScopeError::Malformed)?;
        if !seen.insert(name.as_str()) {
            return Err(TokenScopeError::Malformed);
        }
    }
    Ok(Some(names))
}

/// The v1 claim set, additive to the existing token-scope fields. `v`, `workspace`, `role` and
/// `grant_epoch` are all required; `services` is optional. Every constructor and every read
/// re-applies these rules, so an unvalidated claim cannot travel on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TokenScopeClaims {
    /// The shape's version; always [`TOKEN_SCOPE_VERSION`] for a validated value.
    pub v: u8,
    /// The console workspace's 32-lower-hex id, taken from the verified token record.
    pub workspace: String,
    /// The verified record's role.
    pub role: TokenRole,
    /// The epoch the token was minted at.
    pub grant_epoch: u64,
    /// Service names projected from the record's tools; absent means no narrowing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub services: Option<Vec<String>>,
}

impl TokenScopeClaims {
    /// Build and validate a v1 claim set.
    pub fn new(
        workspace: &str,
        role: TokenRole,
        grant_epoch: u64,
        services: Option<Vec<String>>,
    ) -> Result<Self, TokenScopeError> {
        if !is_lower_hex(workspace, 32) || grant_epoch == 0 {
            return Err(TokenScopeError::Malformed);
        }
        Ok(Self {
            v: TOKEN_SCOPE_VERSION,
            workspace: workspace.to_owned(),
            role,
            grant_epoch,
            services: validate_services(services)?,
        })
    }

    /// Read a v1 claim set, re-applying every validation rule. A missing `v` is not v1; a present
    /// but unknown `v` is refused whole rather than decoded as the fields this build knows.
    pub fn from_value(value: &Value) -> Result<Self, TokenScopeError> {
        let object = value.as_object().ok_or(TokenScopeError::Malformed)?;
        let v = match object.get("v") {
            Some(Value::Number(number)) => number.as_u64().ok_or(TokenScopeError::Malformed)?,
            Some(_) => return Err(TokenScopeError::UnsupportedVersion),
            None => return Err(TokenScopeError::Malformed),
        };
        if v != u64::from(TOKEN_SCOPE_VERSION) {
            return Err(TokenScopeError::UnsupportedVersion);
        }
        let workspace = hex_member(object, "workspace", 32)?;
        let role = TokenRole::parse(string_member(object, "role")?)?;
        let grant_epoch = u64_member(object, "grant_epoch")?;
        if grant_epoch == 0 {
            return Err(TokenScopeError::Malformed);
        }
        let services = match object.get("services") {
            None => None,
            Some(_) => validate_services(Some(string_array_member(object, "services")?))?,
        };
        Ok(Self {
            v: TOKEN_SCOPE_VERSION,
            workspace: workspace.to_owned(),
            role,
            grant_epoch,
            services,
        })
    }

    /// Whether this build understands the shape's version.
    pub fn understood(&self) -> bool {
        self.v == TOKEN_SCOPE_VERSION
    }
}

impl<'de> Deserialize<'de> for TokenScopeClaims {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// A permanent token's scope, as the console's authenticated channel forwards it.
///
/// **Dual read.** `v` absent is today's scope, byte for byte, with no claims. `v: 1` carries the
/// v1 claim set; a partial v1 is malformed and any other `v` is refused whole. An old device never
/// sees a claim it must enforce — adding a member to the frame changes no authorization path here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenScope {
    /// The token record's id (never the `srm_` secret), for the audit line.
    pub token_id: String,
    /// The device the console resolved the token to.
    pub device_id: String,
    /// The registry tools the token allows.
    pub scopes: Vec<String>,
    /// Whether the token's record consented to destructive tools.
    pub allow_destructive: bool,
    /// The token's expiry in Unix milliseconds, when it has one. Omitted when absent.
    pub expires_at_ms: Option<u64>,
    /// The versioned claims, present only when the wire carried a `v`.
    pub claims: Option<TokenScopeClaims>,
}

impl Serialize for TokenScope {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // A `flatten` field would sort the members through a map; writing them here keeps both
        // shapes byte-stable, which is what the golden fixtures pin.
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("token_id", &self.token_id)?;
        map.serialize_entry("device_id", &self.device_id)?;
        map.serialize_entry("scopes", &self.scopes)?;
        map.serialize_entry("allow_destructive", &self.allow_destructive)?;
        if let Some(expires_at_ms) = &self.expires_at_ms {
            map.serialize_entry("expires_at_ms", expires_at_ms)?;
        }
        if let Some(claims) = &self.claims {
            map.serialize_entry("v", &claims.v)?;
            map.serialize_entry("workspace", &claims.workspace)?;
            map.serialize_entry("role", &claims.role)?;
            map.serialize_entry("grant_epoch", &claims.grant_epoch)?;
            if let Some(services) = &claims.services {
                map.serialize_entry("services", services)?;
            }
        }
        map.end()
    }
}

impl TokenScope {
    /// Read either shape: legacy when `v` is absent, v1 when it is 1, otherwise a whole refusal.
    pub fn from_value(value: &Value) -> Result<Self, TokenScopeError> {
        let object = value.as_object().ok_or(TokenScopeError::Malformed)?;
        let legacy = Self {
            token_id: string_member(object, "token_id")?.to_owned(),
            device_id: string_member(object, "device_id")?.to_owned(),
            scopes: string_array_member(object, "scopes")?,
            allow_destructive: bool_member(object, "allow_destructive")?,
            expires_at_ms: match object.get("expires_at_ms") {
                None | Some(Value::Null) => None,
                Some(_) => Some(u64_member(object, "expires_at_ms")?),
            },
            claims: None,
        };
        if !object.contains_key("v") {
            return Ok(legacy);
        }
        let claims = TokenScopeClaims::from_value(value)?;
        Ok(Self {
            claims: Some(claims),
            ..legacy
        })
    }

    /// Whether every claim this scope carries is one this build understands.
    pub fn understood(&self) -> bool {
        self.claims
            .as_ref()
            .is_none_or(TokenScopeClaims::understood)
    }
}

impl<'de> Deserialize<'de> for TokenScope {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Self::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// The answer a device sends back for a frame.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Answer {
    /// The correlation id the frame carried.
    pub id: u64,
    /// The machine journal's `seq` for the outcome half, when the device named one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_seq: Option<u64>,
    /// The JSON-RPC body: exactly one of `result` and `error`.
    #[serde(flatten)]
    pub body: Body,
}

/// The JSON-RPC body of an answer.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Body {
    /// A successful call's body.
    Result { result: Value },
    /// A failed call's body.
    Error { error: Value },
}

#[cfg(test)]
mod entry_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_entry_call_is_an_optional_additive_frame_member() {
        let plain = Frame::call(
            7,
            json!({"jsonrpc": "2.0", "method": "tools/list", "id": 1}),
        );
        let text = serde_json::to_value(&plain).expect("the frame serializes");
        assert!(
            text.get("entry").is_none(),
            "a frame without an entry call writes no member"
        );

        let mut calling = plain.clone();
        calling.entry = Some(EntryCall::new(
            ENTRY_OP_EXCHANGE,
            json!({"token": "00".repeat(32)}),
        ));
        let text = serde_json::to_value(&calling).expect("the frame serializes");
        assert_eq!(text["entry"]["v"], 1);
        assert_eq!(text["entry"]["op"], "auth.exchange");
        let read: Frame = serde_json::from_value(text).expect("the frame reads");
        assert_eq!(read.entry, calling.entry);
    }

    #[test]
    fn an_entry_call_refuses_an_unknown_version_op_or_oversized_body() {
        let good = EntryCall::new(ENTRY_OP_REFRESH, json!({"refresh": "00".repeat(32)}));
        assert_eq!(good.validate(), Ok(()));

        let mut wrong_version = good.clone();
        wrong_version.v = 2;
        assert_eq!(
            wrong_version.validate(),
            Err(EntryCallError::UnsupportedVersion)
        );

        let mut unknown = good.clone();
        unknown.op = "auth.logout".to_owned();
        assert_eq!(unknown.validate(), Err(EntryCallError::UnknownOp));

        let oversized = EntryCall::new(
            ENTRY_OP_REFRESH,
            json!({"x": "a".repeat(MAX_ENTRY_BODY_BYTES)}),
        );
        assert_eq!(oversized.validate(), Err(EntryCallError::Malformed));

        let not_an_object = EntryCall::new(ENTRY_OP_REFRESH, json!(["x"]));
        assert_eq!(not_an_object.validate(), Err(EntryCallError::Malformed));
    }

    #[test]
    fn an_entry_reply_names_one_code_and_never_echoes_a_credential() {
        let refused = EntryReply::refused("bad_credential");
        let text = serde_json::to_value(&refused).expect("the reply serializes");
        assert_eq!(text["ok"], false);
        assert_eq!(text["body"]["error"], "bad_credential");
        let read: EntryReply = serde_json::from_value(text).expect("the reply reads");
        assert_eq!(read, refused);

        let ok = EntryReply::ok(json!({"assertion": "x"}));
        assert!(ok.ok);
    }

    fn entry_http_fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../device/tests/fixtures/entry/entry-http-v1.json"
        ))
        .expect("the http entry fixture parses")
    }

    fn valid_http_body() -> Value {
        entry_http_fixture()["request"]["body"].clone()
    }

    #[test]
    fn entry_http_v1_round_trips_and_refuses_an_unknown_schema() {
        let fixture = entry_http_fixture();
        let frame_id = fixture["frame_id"].as_u64().expect("frame id is a number");
        assert_eq!(frame_id, 7);

        let call: EntryCall =
            serde_json::from_value(fixture["request"].clone()).expect("the fixture request reads");
        assert_eq!(call.validate(), Ok(()));
        assert_eq!(
            serde_json::to_value(&call).expect("the call serializes"),
            fixture["request"]
        );

        let reply: EntryReply =
            serde_json::from_value(fixture["reply"].clone()).expect("the fixture reply reads");
        assert_eq!(
            serde_json::to_value(&reply).expect("the reply serializes"),
            fixture["reply"]
        );

        let frame = Frame::entry(frame_id, call);
        let text = serde_json::to_value(&frame).expect("the frame serializes");
        assert_eq!(text["id"], 7);
        assert_eq!(text["entry"]["op"], "http.request");

        let refused: EntryCall =
            serde_json::from_value(fixture["refuses_unknown_schema"]["request"].clone())
                .expect("the unknown-schema request reads");
        assert_eq!(refused.validate(), Err(EntryCallError::Malformed));

        let mut unknown = refused;
        unknown.body = valid_http_body();
        unknown.op = "http.unknown".to_owned();
        assert_eq!(unknown.validate(), Err(EntryCallError::UnknownOp));
    }

    #[test]
    fn an_http_entry_body_over_8mib_is_malformed_but_bootstrap_keeps_64kib() {
        let mut over_body = valid_http_body();
        over_body["body_b64"] = json!("a".repeat(MAX_ENTRY_HTTP_BODY_BYTES));
        let over = EntryCall::new(ENTRY_OP_HTTP_REQUEST, over_body);
        assert_eq!(over.validate(), Err(EntryCallError::Malformed));

        let mut middle_body = valid_http_body();
        middle_body["body_b64"] = json!("a".repeat(128 * 1024));
        let middle_http = EntryCall::new(ENTRY_OP_HTTP_REQUEST, middle_body.clone());
        assert_eq!(middle_http.validate(), Ok(()));

        let middle_bootstrap = EntryCall::new(ENTRY_OP_REFRESH, middle_body);
        assert_eq!(middle_bootstrap.validate(), Err(EntryCallError::Malformed));
    }

    #[test]
    fn an_entry_http_inner_body_must_name_its_schema_route_and_request_id() {
        let valid = valid_http_body();
        let refused = |body: Value| {
            let call = EntryCall::new(ENTRY_OP_HTTP_REQUEST, body);
            assert_eq!(call.validate(), Err(EntryCallError::Malformed));
        };

        let mut missing_schema = valid.clone();
        missing_schema
            .as_object_mut()
            .expect("body is object")
            .remove("schema");
        refused(missing_schema);

        let mut wrong_schema = valid.clone();
        wrong_schema["schema"] = json!("entry.request.v999");
        refused(wrong_schema);

        let mut missing_route = valid.clone();
        missing_route
            .as_object_mut()
            .expect("body is object")
            .remove("route");
        refused(missing_route);

        let mut uppercase_request_id = valid.clone();
        uppercase_request_id["request_id"] = json!("0123456789ABCDEF0123456789ABCDEF");
        refused(uppercase_request_id);

        let mut short_request_id = valid.clone();
        short_request_id["request_id"] = json!("0".repeat(31));
        refused(short_request_id);

        let mut long_path = valid.clone();
        long_path["path"] = json!(format!("/{}", "a".repeat(2048)));
        refused(long_path);

        let mut many_headers = valid.clone();
        let mut headers = serde_json::Map::new();
        for i in 0..33 {
            headers.insert(format!("x-{i}"), json!("v"));
        }
        many_headers["headers"] = Value::Object(headers);
        refused(many_headers);

        let mut extra_field = valid;
        extra_field["surprise"] = json!(true);
        refused(extra_field);
    }

    fn entry_route_fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../device/tests/fixtures/entry/entry-route-v1.json"
        ))
        .expect("the route entry fixture parses")
    }

    fn valid_route_body() -> Value {
        entry_route_fixture()["request"]["body"].clone()
    }

    #[test]
    fn entry_route_v1_round_trips_and_refuses_an_unknown_schema() {
        let fixture = entry_route_fixture();
        let frame_id = fixture["frame_id"].as_u64().expect("frame id is a number");
        assert_eq!(frame_id, 7);

        let call: EntryCall =
            serde_json::from_value(fixture["request"].clone()).expect("the fixture request reads");
        assert_eq!(call.validate(), Ok(()));
        assert_eq!(
            serde_json::to_value(&call).expect("the call serializes"),
            fixture["request"]
        );

        let reply: EntryReply =
            serde_json::from_value(fixture["reply"].clone()).expect("the fixture reply reads");
        assert_eq!(
            serde_json::to_value(&reply).expect("the reply serializes"),
            fixture["reply"]
        );

        let frame = Frame::entry(frame_id, call);
        let text = serde_json::to_value(&frame).expect("the frame serializes");
        assert_eq!(text["id"], 7);
        assert_eq!(text["entry"]["op"], "route.grant");

        let refused: EntryCall =
            serde_json::from_value(fixture["refuses_unknown_schema"]["request"].clone())
                .expect("the unknown-schema request reads");
        assert_eq!(refused.validate(), Err(EntryCallError::Malformed));

        let mut unknown = EntryCall::new(ENTRY_OP_ROUTE_GRANT, valid_route_body());
        unknown.op = fixture["refuses_unknown_op"]["op"]
            .as_str()
            .expect("unknown op is a string")
            .to_owned();
        assert_eq!(unknown.validate(), Err(EntryCallError::UnknownOp));
    }

    #[test]
    fn an_entry_route_inner_body_is_a_closed_five_field_set_with_proof() {
        let valid = valid_route_body();
        let refused = |body: Value| {
            let call = EntryCall::new(ENTRY_OP_ROUTE_GRANT, body);
            assert_eq!(call.validate(), Err(EntryCallError::Malformed));
        };

        for field in ["schema", "service", "target", "assertion", "proof"] {
            let mut missing = valid.clone();
            missing
                .as_object_mut()
                .expect("body is object")
                .remove(field);
            refused(missing);
        }

        let mut wrong_schema = valid.clone();
        wrong_schema["schema"] = json!("entry.route.v999");
        refused(wrong_schema);

        let mut uppercase_service = valid.clone();
        uppercase_service["service"] = json!("Terminal.Create");
        refused(uppercase_service);

        let mut uppercase_target = valid.clone();
        uppercase_target["target"] =
            json!("0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF");
        refused(uppercase_target);

        let mut short_target = valid.clone();
        short_target["target"] = json!("0".repeat(63));
        refused(short_target);

        let mut mistyped_target = valid.clone();
        mistyped_target["target"] = json!(7);
        refused(mistyped_target);

        // A proof bound to another target does not answer a named-target request.
        let mut other_target_proof = valid.clone();
        other_target_proof["proof"]["proof"]["target"] = json!(format!("mcp:{}", "e".repeat(64)));
        refused(other_target_proof);

        let mut bad_proof_signature = valid.clone();
        bad_proof_signature["proof"]["signature"] = json!("zz");
        refused(bad_proof_signature);

        let mut bad_assertion_signature = valid.clone();
        bad_assertion_signature["assertion"]["signature"] = json!("zz");
        refused(bad_assertion_signature);

        let mut extra_field = valid;
        extra_field["surprise"] = json!(true);
        refused(extra_field);
    }

    #[test]
    fn an_entry_route_body_over_the_bootstrap_cap_is_malformed_but_http_keeps_8mib() {
        let mut over_body = valid_route_body();
        over_body["service"] = json!("a".repeat(MAX_ENTRY_BODY_BYTES));
        let over = EntryCall::new(ENTRY_OP_ROUTE_GRANT, over_body);
        assert_eq!(over.validate(), Err(EntryCallError::Malformed));

        let mut middle_body = valid_http_body();
        middle_body["body_b64"] = json!("a".repeat(128 * 1024));
        let middle_http = EntryCall::new(ENTRY_OP_HTTP_REQUEST, middle_body);
        assert_eq!(middle_http.validate(), Ok(()));
    }

    #[test]
    fn an_entry_route_body_may_leave_the_target_to_console_resolution() {
        let mut unresolved = valid_route_body();
        unresolved["target"] = Value::Null;
        let call = EntryCall::new(ENTRY_OP_ROUTE_GRANT, unresolved);
        assert_eq!(call.validate(), Ok(()));
    }

    fn valid_stream_body() -> Value {
        valid_http_body()
    }

    #[test]
    fn a_stream_call_with_the_full_closed_shape_validates() {
        let plain = EntryCall::new(ENTRY_OP_STREAM_REQUEST, valid_stream_body());
        assert_eq!(plain.validate(), Ok(()));

        let mut with_cursor = valid_stream_body();
        with_cursor["cursor"] = json!(0);
        let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, with_cursor);
        assert_eq!(call.validate(), Ok(()));

        let mut later_cursor = valid_stream_body();
        later_cursor["cursor"] = json!(12345);
        let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, later_cursor);
        assert_eq!(call.validate(), Ok(()));
    }

    #[test]
    fn a_stream_call_refuses_missing_unknown_or_bad_cursor_fields() {
        let refused = |body: Value| {
            let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, body);
            assert_eq!(call.validate(), Err(EntryCallError::Malformed));
        };

        let mut missing_route = valid_stream_body();
        missing_route
            .as_object_mut()
            .expect("body is object")
            .remove("route");
        refused(missing_route);

        let mut extra_field = valid_stream_body();
        extra_field["surprise"] = json!(true);
        refused(extra_field);

        let mut extra_with_cursor = valid_stream_body();
        extra_with_cursor["cursor"] = json!(0);
        extra_with_cursor["surprise"] = json!(true);
        refused(extra_with_cursor);

        let mut string_cursor = valid_stream_body();
        string_cursor["cursor"] = json!("0");
        refused(string_cursor);

        let mut negative_cursor = valid_stream_body();
        negative_cursor["cursor"] = json!(-1);
        refused(negative_cursor);

        let mut float_cursor = valid_stream_body();
        float_cursor["cursor"] = json!(1.5);
        refused(float_cursor);

        let mut null_cursor = valid_stream_body();
        null_cursor["cursor"] = Value::Null;
        refused(null_cursor);

        let mut wrong_schema = valid_stream_body();
        wrong_schema["schema"] = json!("entry.request.v999");
        refused(wrong_schema);
    }

    #[test]
    fn a_stream_call_at_the_body_cap_validates_and_one_over_refuses() {
        let mut body = valid_stream_body();
        body["body_b64"] = json!("");
        let base = serde_json::to_vec(&body)
            .expect("the body serializes")
            .len();
        let pad = MAX_ENTRY_STREAM_BODY_BYTES - base;
        body["body_b64"] = json!("a".repeat(pad));
        assert_eq!(
            serde_json::to_vec(&body)
                .expect("the body serializes")
                .len(),
            MAX_ENTRY_STREAM_BODY_BYTES
        );
        let at_cap = EntryCall::new(ENTRY_OP_STREAM_REQUEST, body.clone());
        assert_eq!(at_cap.validate(), Ok(()));

        body["body_b64"] = json!("a".repeat(pad + 1));
        let over_cap = EntryCall::new(ENTRY_OP_STREAM_REQUEST, body);
        assert_eq!(over_cap.validate(), Err(EntryCallError::Malformed));
    }

    fn stream_chunk(seq: u64, body_b64: &str) -> EntryStreamFrame {
        EntryStreamFrame {
            v: 1,
            kind: StreamKind::Chunk,
            seq,
            body_b64: Some(body_b64.to_owned()),
            code: None,
        }
    }

    #[test]
    fn stream_frames_round_trip_each_kind_and_refuse_a_bad_shape() {
        let chunk = stream_chunk(0, "aGk=");
        let text = serde_json::to_value(&chunk).expect("the frame serializes");
        assert_eq!(text["kind"], "chunk");
        assert_eq!(text["body_b64"], "aGk=");
        assert!(text.get("code").is_none(), "chunk carries no code member");
        let read: EntryStreamFrame = serde_json::from_value(text).expect("the frame reads");
        assert_eq!(read, chunk);
        assert_eq!(read.validate(), Ok(()));

        let end = EntryStreamFrame {
            v: 1,
            kind: StreamKind::End,
            seq: 1,
            body_b64: None,
            code: None,
        };
        let text = serde_json::to_value(&end).expect("the frame serializes");
        assert_eq!(text["kind"], "end");
        assert!(text.get("body_b64").is_none());
        assert!(text.get("code").is_none());
        let read: EntryStreamFrame = serde_json::from_value(text).expect("the frame reads");
        assert_eq!(read, end);
        assert_eq!(read.validate(), Ok(()));

        let error = EntryStreamFrame {
            v: 1,
            kind: StreamKind::Error,
            seq: 2,
            body_b64: None,
            code: Some("upstream_closed".to_owned()),
        };
        let text = serde_json::to_value(&error).expect("the frame serializes");
        assert_eq!(text["kind"], "error");
        assert_eq!(text["code"], "upstream_closed");
        assert!(text.get("body_b64").is_none());
        let read: EntryStreamFrame = serde_json::from_value(text).expect("the frame reads");
        assert_eq!(read, error);
        assert_eq!(read.validate(), Ok(()));

        let mut chunk_with_code = chunk.clone();
        chunk_with_code.code = Some("nope".to_owned());
        assert_eq!(chunk_with_code.validate(), Err(EntryCallError::Malformed));

        let mut chunk_without_body = chunk.clone();
        chunk_without_body.body_b64 = None;
        assert_eq!(
            chunk_without_body.validate(),
            Err(EntryCallError::Malformed)
        );

        let mut end_with_body = end.clone();
        end_with_body.body_b64 = Some("aGk=".to_owned());
        assert_eq!(end_with_body.validate(), Err(EntryCallError::Malformed));

        let mut error_with_body = error.clone();
        error_with_body.body_b64 = Some("aGk=".to_owned());
        assert_eq!(error_with_body.validate(), Err(EntryCallError::Malformed));

        let mut error_without_code = error.clone();
        error_without_code.code = None;
        assert_eq!(
            error_without_code.validate(),
            Err(EntryCallError::Malformed)
        );

        let mut wrong_version = chunk.clone();
        wrong_version.v = 2;
        assert_eq!(wrong_version.validate(), Err(EntryCallError::Malformed));
    }

    #[test]
    fn a_stream_chunk_at_the_chunk_cap_validates_and_one_over_refuses() {
        let mut chunk = stream_chunk(0, "");
        let base = serde_json::to_vec(&chunk)
            .expect("the frame serializes")
            .len();
        let pad = MAX_ENTRY_STREAM_CHUNK_BYTES - base;
        chunk.body_b64 = Some("a".repeat(pad));
        assert_eq!(
            serde_json::to_vec(&chunk)
                .expect("the frame serializes")
                .len(),
            MAX_ENTRY_STREAM_CHUNK_BYTES
        );
        assert_eq!(chunk.validate(), Ok(()));

        chunk.body_b64 = Some("a".repeat(pad + 1));
        assert_eq!(chunk.validate(), Err(EntryCallError::Malformed));
    }

    #[test]
    fn a_stream_frame_seq_is_a_single_frame_u64_shape() {
        for bad_seq in [json!(-1), json!(1.5), json!("0")] {
            let text = json!({
                "v": 1, "kind": "chunk", "seq": bad_seq, "body_b64": "aGk=",
            });
            assert!(
                serde_json::from_value::<EntryStreamFrame>(text).is_err(),
                "seq {bad_seq} is not a u64 frame shape"
            );
        }
        for good_seq in [0u64, u64::MAX] {
            let frame = stream_chunk(good_seq, "aGk=");
            assert_eq!(frame.validate(), Ok(()));
        }
    }

    #[test]
    fn frame_entry_stream_is_additive_and_its_constructor_clears_the_rest() {
        let plain = Frame::call(
            7,
            json!({"jsonrpc": "2.0", "method": "tools/list", "id": 1}),
        );
        let text = serde_json::to_value(&plain).expect("the frame serializes");
        assert!(text.get("entry_stream").is_none());
        assert!(text.get("entry_stream_up").is_none());
        let read: Frame = serde_json::from_value(text).expect("the frame reads");
        assert_eq!(read.entry_stream, None);
        assert_eq!(read.entry_stream_up, None);

        let chunk = stream_chunk(0, "aGk=");
        let frame = Frame::entry_stream(9, chunk.clone());
        assert_eq!(frame.entry_stream, Some(chunk));
        assert_eq!(frame.id, 9);
        assert!(frame.mcp.is_none());
        assert!(frame.subscribe.is_none());
        assert!(frame.events.is_none());
        assert!(frame.unsubscribe.is_none());
        assert!(frame.grant.is_none());
        assert!(frame.token.is_none());
        assert!(frame.principal.is_none());
        assert!(frame.trace.is_none());
        assert!(frame.control.is_none());
        assert!(frame.entry.is_none());
        assert!(frame.revocations.is_none());
        assert!(frame.entry_stream_up.is_none());

        let text = serde_json::to_value(&frame).expect("the frame serializes");
        assert_eq!(text["entry_stream"]["kind"], "chunk");
        let read: Frame = serde_json::from_value(text).expect("the frame reads");
        assert_eq!(read.entry_stream, frame.entry_stream);
    }

    #[test]
    fn a_stream_up_frame_round_trips_and_refuses_over_cap_unknown_or_bad_version() {
        let up = EntryStreamUp {
            v: 1,
            body: json!({"keyframe": true}),
        };
        let text = serde_json::to_value(&up).expect("the up frame serializes");
        let read: EntryStreamUp = serde_json::from_value(text).expect("the up frame reads");
        assert_eq!(read, up);
        assert_eq!(read.validate(), Ok(()));

        let mut wrong_version = up.clone();
        wrong_version.v = 2;
        assert_eq!(wrong_version.validate(), Err(EntryCallError::Malformed));

        let over = EntryStreamUp {
            v: 1,
            body: json!({"x": "a".repeat(MAX_ENTRY_STREAM_UP_BYTES)}),
        };
        assert_eq!(over.validate(), Err(EntryCallError::Malformed));

        assert!(serde_json::from_value::<EntryStreamUp>(
            json!({"v": 1, "body": {}, "surprise": true})
        )
        .is_err());
    }
}
