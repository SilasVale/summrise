//! RouteGrant v1: the signed fact that says *where* one peer may dial another.
//!
//! This is a wire type only - nothing issues, dials or checks it in this slice. A `RouteGrant` is a
//! **route binding, never an authorization decision**: it names the caller, the target and the
//! service, and the callee checks it as a fact inside the same one admission pass that already
//! decides the call. It never substitutes for a grant or token, and no second authorization
//! function or audit row is added for it.
//!
//! Two rules hold for every reader here:
//!
//! * **`v` absent is not v1.** A body with no version is refused as malformed; a version is never
//!   assumed.
//! * **An unknown `v` is refused whole.** A reader never partially decodes a shape it does not know.
//!
//! The signature is carried, not checked: this crate is crypto-free, and the caller and callee
//! verify it against the console key they already pin (P5-2/P5-3). What is checked here is the
//! shape: every id is lowercase hex of its exact length, the candidate list is bounded and each
//! entry is a socket address, the two peers differ, and the service is this door's scheme.
//!
//! As with [`crate::ServiceUri`], serde re-applies validation on read; a wire value cannot smuggle
//! an unvalidated id or an unbounded candidate list past the type.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::service::{ServiceRef, UriScheme};

/// The one shape this build writes.
pub const ROUTE_VERSION: u8 = 1;

/// The most candidates one grant may name. The dialer tries them in order; more than this is a
/// route that is guessing, so it is refused rather than truncated.
pub const MAX_ROUTE_CANDIDATES: usize = 8;

/// The longest life a route may claim, in milliseconds. A route is a routing fact with a short
/// life, not a seven-day grant: a signed address list that outlives its lookup is a stale redirect.
pub const MAX_ROUTE_TTL_MS: u64 = 60_000;

/// Why a route value was refused. The set is closed and every variant is fieldless: no error
/// carries a workspace, a peer id, an address or a path back to a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteError {
    /// A version was present but is not [`ROUTE_VERSION`].
    UnsupportedVersion,
    /// A required member is missing, mistyped, out of bounds, or not a lowercase hex id.
    Malformed,
    /// The signature is not exactly 128 lowercase hex characters.
    BadSignature,
    /// The grant's epoch is below the callee's monotonic pin (P5-3; this inert type never raises it).
    EpochStale,
    /// The grant's expiry has passed (P5-3; this inert type never raises it).
    Expired,
    /// The grant names another target than the peer the channel authenticated (P5-3).
    TargetMismatch,
    /// The grant names another caller than the channel peer (P5-3).
    CallerMismatch,
    /// The grant's service is the panel door's, not this one's.
    WrongDoor,
}

impl fmt::Display for RouteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            RouteError::UnsupportedVersion => "unsupported route version",
            RouteError::Malformed => "malformed route grant",
            RouteError::BadSignature => "bad route signature",
            RouteError::EpochStale => "route grant epoch is stale",
            RouteError::Expired => "route grant has expired",
            RouteError::TargetMismatch => "route grant names another target",
            RouteError::CallerMismatch => "route grant names another caller",
            RouteError::WrongDoor => "route grant names the panel door",
        };
        f.write_str(message)
    }
}

impl std::error::Error for RouteError {}

/// Exactly `bytes` ASCII characters from `[0-9a-f]`. Uppercase and short forms are both refused.
fn is_lower_hex(value: &str, bytes: usize) -> bool {
    value.len() == bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn hex_member<'a>(
    object: &'a Map<String, Value>,
    name: &str,
    bytes: usize,
) -> Result<&'a str, RouteError> {
    match object.get(name) {
        Some(Value::String(text)) if is_lower_hex(text, bytes) => Ok(text),
        _ => Err(RouteError::Malformed),
    }
}

fn u64_member(object: &Map<String, Value>, name: &str) -> Result<u64, RouteError> {
    match object.get(name) {
        Some(Value::Number(number)) => number.as_u64().ok_or(RouteError::Malformed),
        _ => Err(RouteError::Malformed),
    }
}

/// The `v` member of a v1 body: a number that must be [`ROUTE_VERSION`]. A missing or mistyped
/// member is malformed; a well-typed but different number is an unsupported version.
fn version(object: &Map<String, Value>) -> Result<u8, RouteError> {
    match object.get("v") {
        Some(Value::Number(number)) => match number.as_u64() {
            Some(v) if v == u64::from(ROUTE_VERSION) => Ok(ROUTE_VERSION),
            _ => Err(RouteError::UnsupportedVersion),
        },
        _ => Err(RouteError::Malformed),
    }
}

/// Whether `addr` is a `host:port` a dialer could use, and cannot break the canonical message.
///
/// The canonical message separates candidates with `,` and fields with `\n`, so an address that
/// contains either could move a byte across a separator and produce a different grant with the
/// same message. Control and whitespace characters are refused for the same reason.
fn valid_addr(addr: &str) -> bool {
    if addr.is_empty()
        || addr
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == ',')
    {
        return false;
    }
    match addr.rsplit_once(':') {
        Some((host, port)) => !host.is_empty() && port.parse::<u16>().is_ok(),
        None => false,
    }
}

/// How a candidate reaches a peer. The wire spellings are the mesh's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateKind {
    /// A UDP hole-punch address.
    Udp,
    /// A TCP address.
    Tcp,
}

impl CandidateKind {
    /// The v1 spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            CandidateKind::Udp => "udp",
            CandidateKind::Tcp => "tcp",
        }
    }

    /// Parse the closed v1 set; every other string is malformed, never a new kind.
    pub fn parse(value: &str) -> Result<CandidateKind, RouteError> {
        match value {
            "udp" => Ok(CandidateKind::Udp),
            "tcp" => Ok(CandidateKind::Tcp),
            _ => Err(RouteError::Malformed),
        }
    }
}

impl Serialize for CandidateKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for CandidateKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        CandidateKind::parse(&value).map_err(serde::de::Error::custom)
    }
}

/// One signed way to reach the target: `{ "kind", "addr" }`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RouteCandidate {
    /// UDP or TCP.
    pub kind: CandidateKind,
    /// `host:port`, exactly as the peer published it.
    pub addr: String,
}

impl RouteCandidate {
    /// Build and validate one candidate.
    pub fn new(kind: CandidateKind, addr: &str) -> Result<RouteCandidate, RouteError> {
        if !valid_addr(addr) {
            return Err(RouteError::Malformed);
        }
        Ok(RouteCandidate {
            kind,
            addr: addr.to_owned(),
        })
    }

    /// Read one candidate, re-applying the address rule.
    pub fn from_value(value: &Value) -> Result<RouteCandidate, RouteError> {
        let object = value.as_object().ok_or(RouteError::Malformed)?;
        let kind = match object.get("kind") {
            Some(Value::String(kind)) => CandidateKind::parse(kind)?,
            _ => return Err(RouteError::Malformed),
        };
        let addr = match object.get("addr") {
            Some(Value::String(addr)) => addr,
            _ => return Err(RouteError::Malformed),
        };
        RouteCandidate::new(kind, addr)
    }

    /// The signed spelling: `kind:addr`.
    pub fn canonical(&self) -> String {
        format!("{}:{}", self.kind.as_str(), self.addr)
    }
}

impl<'de> Deserialize<'de> for RouteCandidate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        RouteCandidate::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// The v1 grant body: the caller, the target, the service and the signed candidate list.
///
/// Construct one with [`RouteGrantV1::from_value`]; every member is validated on read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RouteGrantV1 {
    /// The shape's version; always [`ROUTE_VERSION`] for a validated value.
    pub v: u8,
    /// The one-shot route id, 16 lowercase hex characters.
    pub id: String,
    /// The 32-lower-hex workspace this route belongs to.
    pub workspace: String,
    /// The 64-lower-hex peer id of the caller.
    pub caller: String,
    /// The 64-lower-hex peer id of the target.
    pub target: String,
    /// The service this route reaches; its scheme is this door's.
    pub service: ServiceRef,
    /// The epoch floor at issue.
    pub grant_epoch: u64,
    /// When the router issued the route, in Unix milliseconds.
    pub issued_at_ms: u64,
    /// When it stops being valid, at most [`MAX_ROUTE_TTL_MS`] after issue.
    pub expires_at_ms: u64,
    /// The ordered ways to reach the target, signed as one list.
    pub candidates: Vec<RouteCandidate>,
}

impl RouteGrantV1 {
    /// Read a v1 body, re-applying every validation rule. A missing `v` is not v1; a present but
    /// unknown `v` is refused whole rather than decoded as the fields this build knows.
    pub fn from_value(value: &Value) -> Result<RouteGrantV1, RouteError> {
        let object = value.as_object().ok_or(RouteError::Malformed)?;
        let v = version(object)?;

        let id = hex_member(object, "id", 16)?.to_owned();
        let workspace = hex_member(object, "workspace", 32)?.to_owned();
        let caller = hex_member(object, "caller", 64)?.to_owned();
        let target = hex_member(object, "target", 64)?.to_owned();
        if caller == target {
            return Err(RouteError::Malformed);
        }

        let service = match object.get("service") {
            Some(service) => serde_json::from_value::<ServiceRef>(service.clone())
                .map_err(|_| RouteError::Malformed)?,
            None => return Err(RouteError::Malformed),
        };
        if !service.understood() {
            return Err(RouteError::UnsupportedVersion);
        }
        if service.scheme != UriScheme::Mcp {
            return Err(RouteError::WrongDoor);
        }

        let grant_epoch = u64_member(object, "grant_epoch")?;
        let issued_at_ms = u64_member(object, "issued_at_ms")?;
        let expires_at_ms = u64_member(object, "expires_at_ms")?;
        // Mirror `PrincipalAssertion::validate`: an inverted or empty lifetime is malformed before
        // the TTL is measured, so a later consumer computing `expires - issued` cannot underflow.
        if issued_at_ms >= expires_at_ms {
            return Err(RouteError::Malformed);
        }
        if expires_at_ms - issued_at_ms > MAX_ROUTE_TTL_MS {
            return Err(RouteError::Malformed);
        }

        let candidates = match object.get("candidates") {
            Some(Value::Array(items))
                if !items.is_empty() && items.len() <= MAX_ROUTE_CANDIDATES =>
            {
                items
                    .iter()
                    .map(RouteCandidate::from_value)
                    .collect::<Result<Vec<_>, _>>()?
            }
            _ => return Err(RouteError::Malformed),
        };

        Ok(RouteGrantV1 {
            v,
            id,
            workspace,
            caller,
            target,
            service,
            grant_epoch,
            issued_at_ms,
            expires_at_ms,
            candidates,
        })
    }

    /// Whether this build knows the shape's version.
    pub fn understood(&self) -> bool {
        self.v == ROUTE_VERSION
    }

    /// The exact bytes the console grant key signs: one field per line, candidates in order as
    /// `kind:addr` joined by `,`, and no trailing separator.
    pub fn canonical_message(&self) -> String {
        let candidates = self
            .candidates
            .iter()
            .map(RouteCandidate::canonical)
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "route\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            self.v,
            self.id,
            self.workspace,
            self.caller,
            self.target,
            self.service.scheme.as_str(),
            self.service.name.as_str(),
            self.grant_epoch,
            self.issued_at_ms,
            self.expires_at_ms,
            candidates
        )
    }
}

impl<'de> Deserialize<'de> for RouteGrantV1 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        RouteGrantV1::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// The signed grant: `{ "route_grant": { ... }, "signature": "<128 hex>" }`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RouteGrantEnvelope {
    /// The validated grant body.
    pub route_grant: RouteGrantV1,
    /// The console grant key's Ed25519 signature over [`RouteGrantV1::canonical_message`].
    pub signature: String,
}

impl RouteGrantEnvelope {
    /// Read an envelope, re-applying body and signature validation.
    pub fn from_value(value: &Value) -> Result<RouteGrantEnvelope, RouteError> {
        let object = value.as_object().ok_or(RouteError::Malformed)?;
        let route_grant =
            RouteGrantV1::from_value(object.get("route_grant").ok_or(RouteError::Malformed)?)?;
        let signature = match object.get("signature") {
            Some(Value::String(text)) if is_lower_hex(text, 128) => text.clone(),
            _ => return Err(RouteError::BadSignature),
        };
        Ok(RouteGrantEnvelope {
            route_grant,
            signature,
        })
    }

    /// Whether this build knows the grant's version.
    pub fn understood(&self) -> bool {
        self.route_grant.understood()
    }

    /// The signed bytes, delegated to the body.
    pub fn canonical_message(&self) -> String {
        self.route_grant.canonical_message()
    }
}

impl<'de> Deserialize<'de> for RouteGrantEnvelope {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        RouteGrantEnvelope::from_value(&value).map_err(serde::de::Error::custom)
    }
}
