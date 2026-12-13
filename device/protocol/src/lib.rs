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

pub mod revocations;

mod frame;

pub use frame::Frame;

mod entry;

pub use entry::{
    EntryCall, EntryCallError, ENTRY_CALL_VERSION, ENTRY_OP_EXCHANGE, ENTRY_OP_HTTP_REQUEST,
    ENTRY_OP_REFRESH, ENTRY_OP_ROUTE_GRANT, ENTRY_OP_STREAM_REQUEST, MAX_ENTRY_BODY_BYTES,
    MAX_ENTRY_HTTP_BODY_BYTES, MAX_ENTRY_HTTP_REPLY_BYTES, MAX_ENTRY_STREAM_BODY_BYTES,
    MAX_ENTRY_STREAM_CHUNK_BYTES, MAX_ENTRY_STREAM_UP_BYTES,
};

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

    pub(super) fn valid_http_body() -> Value {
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

    fn entry_route_fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../device/tests/fixtures/entry/entry-route-v1.json"
        ))
        .expect("the route entry fixture parses")
    }

    pub(super) fn valid_route_body() -> Value {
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

    pub(super) fn stream_chunk(seq: u64, body_b64: &str) -> EntryStreamFrame {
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
