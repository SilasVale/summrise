//! Resolve v1: the versioned request a console router reads and the bounded reply it writes.
//!
//! This is a wire type only - nothing calls it in this slice. The router that consumes it and the
//! door that maps its answers are later slices; neither shape is ever sent to a device.
//!
//! Two rules hold for every reader here:
//!
//! * **`v` absent means the legacy bare name.** A request with no version is carried unchanged,
//!   never read as v1.
//! * **An unknown `v` is refused whole.** A reader never partially decodes a shape it does not know.
//!
//! The caller's workspace is never on this wire: it comes from the verified principal, so a client
//! cannot name, guess or probe one. As with [`crate::ServiceUri`], serde re-applies validation on
//! read; a wire value cannot smuggle an unvalidated name or an unbounded list past the type.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::service::{ServiceRef, UriScheme};

/// The one shape this build writes.
pub const RESOLVE_VERSION: u8 = 1;

/// The most holders one reply carries. More than this is ambiguity, and it is truncated.
pub const MAX_RESOLVE_HOLDERS: usize = 10;

/// Why a resolve value was refused. The set is closed and every variant is fieldless: no error
/// carries a device id, a name, or anything else from another workspace back to a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolveWireError {
    /// A version was present but is not [`RESOLVE_VERSION`].
    UnsupportedVersion,
    /// A member is missing, mistyped, out of bounds, or not a lowercase hex id.
    Malformed,
}

impl fmt::Display for ResolveWireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            ResolveWireError::UnsupportedVersion => "unsupported resolve version",
            ResolveWireError::Malformed => "malformed resolve value",
        };
        f.write_str(message)
    }
}

impl std::error::Error for ResolveWireError {}

/// Exactly `64` ASCII characters from `[0-9a-f]`. Uppercase and short forms are both refused.
fn is_lower_hex_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

/// Read the `v` member of a v1 body: a number that must be [`RESOLVE_VERSION`]. A missing or
/// mistyped member is malformed; a well-typed but different number is an unsupported version.
fn version(object: &Map<String, Value>) -> Result<u8, ResolveWireError> {
    match object.get("v") {
        Some(Value::Number(number)) => match number.as_u64() {
            Some(v) if v == u64::from(RESOLVE_VERSION) => Ok(RESOLVE_VERSION),
            _ => Err(ResolveWireError::UnsupportedVersion),
        },
        _ => Err(ResolveWireError::Malformed),
    }
}

/// What a reply says happened. The set is closed, and it is deliberately smaller than the
/// router's reasons: `OutOfScope`, `Offline` and `CrossWorkspace` have no spelling here and all
/// read as [`Resolution::Unknown`], because a distinct answer would be a cross-workspace oracle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// Exactly one in-scope online holder.
    Resolved,
    /// More than one, bounded.
    Ambiguous,
    /// None - including out-of-scope, offline and cross-workspace.
    Unknown,
    /// The resolved device fails the workspace profile.
    PolicyDenied,
}

impl Resolution {
    /// The v1 spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Resolution::Resolved => "resolved",
            Resolution::Ambiguous => "ambiguous",
            Resolution::Unknown => "unknown",
            Resolution::PolicyDenied => "policy_denied",
        }
    }

    /// Parse the closed v1 set; every other string is malformed, never a new kind.
    pub fn parse(value: &str) -> Result<Resolution, ResolveWireError> {
        match value {
            "resolved" => Ok(Resolution::Resolved),
            "ambiguous" => Ok(Resolution::Ambiguous),
            "unknown" => Ok(Resolution::Unknown),
            "policy_denied" => Ok(Resolution::PolicyDenied),
            _ => Err(ResolveWireError::Malformed),
        }
    }
}

impl Serialize for Resolution {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Resolution {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Resolution::parse(&value).map_err(serde::de::Error::custom)
    }
}

/// One candidate a reply may name: an in-scope, token-allowed device id and its operator label.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ResolveHolder {
    /// The 64-lowercase-hex device id.
    pub id: String,
    /// The operator's label, when the directory has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Whether the device is online. A v1 writer emits only `true`; a reader treats `false` as
    /// unknown rather than as a candidate.
    pub online: bool,
}

impl ResolveHolder {
    /// An online holder for `id`, with the operator label when one is known.
    pub fn online(id: &str, name: Option<&str>) -> Result<ResolveHolder, ResolveWireError> {
        if !is_lower_hex_id(id) {
            return Err(ResolveWireError::Malformed);
        }
        Ok(ResolveHolder {
            id: id.to_owned(),
            name: name.map(str::to_owned),
            online: true,
        })
    }

    /// Read one holder, re-applying the id rule.
    pub fn from_value(value: &Value) -> Result<ResolveHolder, ResolveWireError> {
        let object = value.as_object().ok_or(ResolveWireError::Malformed)?;
        let id = match object.get("id") {
            Some(Value::String(id)) if is_lower_hex_id(id) => id.clone(),
            _ => return Err(ResolveWireError::Malformed),
        };
        let name = match object.get("name") {
            None => None,
            Some(Value::String(name)) => Some(name.clone()),
            _ => return Err(ResolveWireError::Malformed),
        };
        let online = match object.get("online") {
            Some(Value::Bool(online)) => *online,
            _ => return Err(ResolveWireError::Malformed),
        };
        Ok(ResolveHolder { id, name, online })
    }
}

impl<'de> Deserialize<'de> for ResolveHolder {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        ResolveHolder::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// The bounded answer to one resolve: never a workspace, never a foreign id, never a guess.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ResolveReply {
    /// The shape's version; [`RESOLVE_VERSION`] for a validated value.
    pub v: u8,
    /// What happened, from the closed [`Resolution`] set.
    pub resolution: Resolution,
    /// The resolved device id; present only for `resolved` and `policy_denied`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// The bounded candidates; present only for `ambiguous` and `resolved`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub holders: Vec<ResolveHolder>,
    /// Whether more candidates existed than [`MAX_RESOLVE_HOLDERS`].
    pub truncated: bool,
}

impl ResolveReply {
    /// Nothing in scope: also every out-of-scope, offline and cross-workspace answer.
    pub fn unknown() -> ResolveReply {
        ResolveReply {
            v: RESOLVE_VERSION,
            resolution: Resolution::Unknown,
            device: None,
            holders: Vec::new(),
            truncated: false,
        }
    }

    /// Exactly one in-scope online holder, named by its device id.
    pub fn resolved(
        device: &str,
        holders: Vec<ResolveHolder>,
    ) -> Result<ResolveReply, ResolveWireError> {
        ResolveReply::holding(Resolution::Resolved, Some(device), holders)
    }

    /// More than one in-scope online holder; the list is capped and says so.
    pub fn ambiguous(holders: Vec<ResolveHolder>) -> Result<ResolveReply, ResolveWireError> {
        if holders.len() < 2 {
            return Err(ResolveWireError::Malformed);
        }
        ResolveReply::holding(Resolution::Ambiguous, None, holders)
    }

    /// One device resolved, and the workspace profile refused it.
    pub fn policy_denied(device: &str) -> Result<ResolveReply, ResolveWireError> {
        ResolveReply::holding(Resolution::PolicyDenied, Some(device), Vec::new())
    }

    fn holding(
        resolution: Resolution,
        device: Option<&str>,
        holders: Vec<ResolveHolder>,
    ) -> Result<ResolveReply, ResolveWireError> {
        let device = match device {
            Some(device) if is_lower_hex_id(device) => Some(device.to_owned()),
            Some(_) => return Err(ResolveWireError::Malformed),
            None => None,
        };
        let mut holders = holders;
        let truncated = holders.len() > MAX_RESOLVE_HOLDERS;
        holders.truncate(MAX_RESOLVE_HOLDERS);
        let reply = ResolveReply {
            v: RESOLVE_VERSION,
            resolution,
            device,
            holders,
            truncated,
        };
        reply.validate()?;
        Ok(reply)
    }

    /// The shape's own rules: a member appears only where its resolution allows it, and the list
    /// is never longer than the cap.
    fn validate(&self) -> Result<(), ResolveWireError> {
        if self.v != RESOLVE_VERSION || self.holders.len() > MAX_RESOLVE_HOLDERS {
            return Err(ResolveWireError::Malformed);
        }
        if self.truncated && self.holders.len() != MAX_RESOLVE_HOLDERS {
            return Err(ResolveWireError::Malformed);
        }
        match self.resolution {
            Resolution::Resolved | Resolution::PolicyDenied => {
                if self.device.is_none() {
                    return Err(ResolveWireError::Malformed);
                }
            }
            Resolution::Ambiguous | Resolution::Unknown => {
                if self.device.is_some() {
                    return Err(ResolveWireError::Malformed);
                }
            }
        }
        match self.resolution {
            Resolution::Resolved => {
                if self.holders.is_empty() {
                    return Err(ResolveWireError::Malformed);
                }
            }
            Resolution::Ambiguous => {
                if self.holders.len() < 2 {
                    return Err(ResolveWireError::Malformed);
                }
            }
            Resolution::Unknown | Resolution::PolicyDenied => {
                if !self.holders.is_empty() {
                    return Err(ResolveWireError::Malformed);
                }
            }
        }
        Ok(())
    }

    /// Read a reply, re-applying every rule. A holder that is not online collapses the whole
    /// reply to [`ResolveReply::unknown`]: a v1 reader never routes to a device it cannot see.
    pub fn from_value(value: &Value) -> Result<ResolveReply, ResolveWireError> {
        let object = value.as_object().ok_or(ResolveWireError::Malformed)?;
        let v = version(object)?;
        let resolution = match object.get("resolution") {
            Some(Value::String(name)) => Resolution::parse(name)?,
            _ => return Err(ResolveWireError::Malformed),
        };
        let device = match object.get("device") {
            None => None,
            Some(Value::String(device)) if is_lower_hex_id(device) => Some(device.clone()),
            _ => return Err(ResolveWireError::Malformed),
        };
        let holders = match object.get("holders") {
            None => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(ResolveHolder::from_value)
                .collect::<Result<Vec<_>, _>>()?,
            _ => return Err(ResolveWireError::Malformed),
        };
        let truncated = match object.get("truncated") {
            None => false,
            Some(Value::Bool(truncated)) => *truncated,
            _ => return Err(ResolveWireError::Malformed),
        };
        let reply = ResolveReply {
            v,
            resolution,
            device,
            holders,
            truncated,
        };
        reply.validate()?;
        if reply.holders.iter().any(|holder| !holder.online) {
            return Ok(ResolveReply::unknown());
        }
        Ok(reply)
    }

    /// Whether this build knows the shape's version.
    pub fn understood(&self) -> bool {
        self.v == RESOLVE_VERSION
    }
}

impl<'de> Deserialize<'de> for ResolveReply {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        ResolveReply::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// A v1 resolve request: one [`ServiceRef`], and nothing that could name a workspace or a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ResolveRequestV1 {
    /// The shape's version; [`RESOLVE_VERSION`] for a validated value.
    pub v: u8,
    /// The service to resolve. Its scheme is the door's, and `panel` here is the wrong door.
    pub service: ServiceRef,
}

impl ResolveRequestV1 {
    /// The v1 request for `service`.
    pub fn new(service: ServiceRef) -> ResolveRequestV1 {
        ResolveRequestV1 {
            v: RESOLVE_VERSION,
            service,
        }
    }

    /// Read a v1 request, re-applying the [`ServiceRef`] rules and refusing a future version of it.
    pub fn from_value(value: &Value) -> Result<ResolveRequestV1, ResolveWireError> {
        let object = value.as_object().ok_or(ResolveWireError::Malformed)?;
        let v = version(object)?;
        let service = match object.get("service") {
            Some(service) => serde_json::from_value::<ServiceRef>(service.clone())
                .map_err(|_| ResolveWireError::Malformed)?,
            None => return Err(ResolveWireError::Malformed),
        };
        if !service.understood() {
            return Err(ResolveWireError::UnsupportedVersion);
        }
        Ok(ResolveRequestV1 { v, service })
    }

    /// Whether this build knows the shape's version.
    pub fn understood(&self) -> bool {
        self.v == RESOLVE_VERSION
    }

    /// Whether this request addresses the other door. `panel://` is a well-formed [`ServiceRef`],
    /// so it parses here; the router refuses it before any lookup.
    pub fn wrong_door(&self) -> bool {
        self.service.scheme != UriScheme::Mcp
    }
}

impl<'de> Deserialize<'de> for ResolveRequestV1 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        ResolveRequestV1::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// The dual-read request. A value without a `v` member is the legacy bare name, carried byte for
/// byte; a v1 body is the versioned request; any other version is refused whole.
#[derive(Clone, Debug, PartialEq)]
pub enum ResolveRequest {
    /// No version: today's bare name, for one more release (ADR N5).
    Legacy(Value),
    /// The versioned request.
    V1(ResolveRequestV1),
}

impl ResolveRequest {
    /// Read either shape, refusing an unknown version whole.
    pub fn from_value(value: &Value) -> Result<ResolveRequest, ResolveWireError> {
        match value.as_object() {
            Some(object) if object.contains_key("v") => {
                Ok(ResolveRequest::V1(ResolveRequestV1::from_value(value)?))
            }
            _ => Ok(ResolveRequest::Legacy(value.clone())),
        }
    }

    /// Whether this request addresses the other door; the legacy path is not a door decision.
    pub fn wrong_door(&self) -> bool {
        match self {
            ResolveRequest::Legacy(_) => false,
            ResolveRequest::V1(request) => request.wrong_door(),
        }
    }
}

impl Serialize for ResolveRequest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            ResolveRequest::Legacy(value) => value.serialize(serializer),
            ResolveRequest::V1(request) => request.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ResolveRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        ResolveRequest::from_value(&value).map_err(serde::de::Error::custom)
    }
}

impl TryFrom<Value> for ResolveRequest {
    type Error = ResolveWireError;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        ResolveRequest::from_value(&value)
    }
}

impl From<ResolveRequest> for Value {
    fn from(request: ResolveRequest) -> Value {
        match request {
            ResolveRequest::Legacy(raw) => raw,
            ResolveRequest::V1(request) => serde_json::to_value(request).expect("a wire shape"),
        }
    }
}
