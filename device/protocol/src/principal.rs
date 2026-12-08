//! PrincipalAssertion v1 and HolderProof v1: the inert wire shapes of a portable principal
//! identity, and the canonical-JSON helper both ends of a holder proof agree on.
//!
//! This is a wire type only - nothing calls it in this slice. The console mints an assertion, the
//! client signs a proof with a holder key it keeps, and the device verifies both in later slices;
//! the one `summrise_core::auth::authorize` call at the target stays the only authorization
//! decision. An assertion is an identity and workspace-membership fact, never a second policy.
//!
//! Three rules hold for every reader here:
//!
//! * **An unknown `v` is refused whole.** A reader never partially decodes a shape it does not
//!   know, and inside a present principal member an absent `v` is not the legacy shape - the
//!   member itself is new, so it is an unsupported version, not a value to guess at.
//! * **Serde is not the check.** Every field is re-validated on read: ids are exactly the
//!   lowercase hex length the design names, services are parsed [`ServiceName`]s with no
//!   duplicates, and the lifetime is re-checked against [`MAX_ASSERTION_TTL_MS`].
//! * **One authority credential per frame.** A value carrying an assertion together with a grant
//!   or a token is `Malformed`; dual-read is either shape or the other, never both.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::service::ServiceName;
use crate::{GrantEnvelope, TokenScope};

/// The one assertion shape this build writes.
pub const ASSERTION_VERSION: u8 = 1;

/// The one holder-proof shape this build writes.
pub const PROOF_VERSION: u8 = 1;

/// The longest lifetime an assertion may claim: one hour.
///
/// The device re-checks it on read, so a clock or a buggy mint cannot stretch a credential past
/// this. Revocation lag is bounded by it, while an offline device still works inside it.
pub const MAX_ASSERTION_TTL_MS: u64 = 60 * 60 * 1000;

/// The most services one assertion may narrow a principal to.
pub const MAX_SERVICES: usize = 128;

/// The most bytes one principal credential may occupy on the wire.
pub const MAX_CREDENTIAL_BYTES: usize = 8192;

/// Why a principal value was refused.
///
/// The set is closed and every variant is fieldless: no error carries an id, a workspace, a
/// role, a service or a signature back to a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrincipalWireError {
    /// A version was present but is not the one shape this build knows.
    UnsupportedVersion,
    /// A member is missing, mistyped, out of bounds, or not the exact lowercase hex/id shape.
    Malformed,
    /// A signature member is not exactly 128 lowercase hex characters.
    BadSignature,
}

impl fmt::Display for PrincipalWireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            PrincipalWireError::UnsupportedVersion => "unsupported principal version",
            PrincipalWireError::Malformed => "malformed principal value",
            PrincipalWireError::BadSignature => "malformed principal signature",
        };
        f.write_str(message)
    }
}

impl std::error::Error for PrincipalWireError {}

/// Exactly `len` ASCII characters from `[0-9a-f]`. Uppercase and short forms are both refused.
fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn hex_member(
    object: &Map<String, Value>,
    name: &str,
    len: usize,
) -> Result<String, PrincipalWireError> {
    match object.get(name) {
        Some(Value::String(text)) if is_lower_hex(text, len) => Ok(text.clone()),
        _ => Err(PrincipalWireError::Malformed),
    }
}

fn u64_member(object: &Map<String, Value>, name: &str) -> Result<u64, PrincipalWireError> {
    match object.get(name) {
        Some(Value::Number(number)) => number.as_u64().ok_or(PrincipalWireError::Malformed),
        _ => Err(PrincipalWireError::Malformed),
    }
}

/// Read the `v` member of a versioned body.
///
/// A missing member is an unsupported version, not the legacy shape: these members only exist
/// inside a shape that is already versioned. A mistyped one is malformed; a well-typed but
/// different number is an unsupported version.
fn version(object: &Map<String, Value>, expected: u8) -> Result<u8, PrincipalWireError> {
    match object.get("v") {
        Some(Value::Number(number)) => match number.as_u64() {
            Some(v) if v == u64::from(expected) => Ok(expected),
            _ => Err(PrincipalWireError::UnsupportedVersion),
        },
        None => Err(PrincipalWireError::UnsupportedVersion),
        _ => Err(PrincipalWireError::Malformed),
    }
}

/// Who a principal is in one workspace. The set is closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// A workspace member: cannot call services at a device.
    Member,
    /// An operator: may call the services the workspace granted.
    Operator,
    /// An administrator: the operator's calls plus the admin doors.
    Admin,
}

impl Role {
    /// The v1 spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Member => "member",
            Role::Operator => "operator",
            Role::Admin => "admin",
        }
    }

    /// Parse the closed v1 set; every other string is malformed, never a new role.
    pub fn parse(value: &str) -> Result<Role, PrincipalWireError> {
        match value {
            "member" => Ok(Role::Member),
            "operator" => Ok(Role::Operator),
            "admin" => Ok(Role::Admin),
            _ => Err(PrincipalWireError::Malformed),
        }
    }
}

impl Serialize for Role {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Role {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Role::parse(&value).map_err(serde::de::Error::custom)
    }
}

/// The workspace's policy as the assertion carries it. It can only restrict, never widen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    /// The workspace's ordinary policy.
    Open,
    /// Strict: a workspace-wide audience is refused at a device; only a per-device one is minted.
    Strict,
}

impl Policy {
    /// The v1 spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Policy::Open => "open",
            Policy::Strict => "strict",
        }
    }

    /// Parse the closed v1 set.
    pub fn parse(value: &str) -> Result<Policy, PrincipalWireError> {
        match value {
            "open" => Ok(Policy::Open),
            "strict" => Ok(Policy::Strict),
            _ => Err(PrincipalWireError::Malformed),
        }
    }
}

impl Serialize for Policy {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Policy {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Policy::parse(&value).map_err(serde::de::Error::custom)
    }
}

/// Who an assertion is for: the whole workspace, one device, or one named service.
///
/// The grammar is closed: `workspace`, `device:<64 lowercase hex>`, or `service:<service name>`.
/// An unknown form is refused rather than read as the nearest one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Audience {
    /// Any door in the workspace, subject to the workspace policy.
    Workspace,
    /// One device, by its 64-hex id.
    Device(String),
    /// One named service.
    Service(ServiceName),
}

impl Audience {
    /// Parse the closed v1 grammar.
    pub fn parse(value: &str) -> Result<Audience, PrincipalWireError> {
        if value == "workspace" {
            return Ok(Audience::Workspace);
        }
        if let Some(device) = value.strip_prefix("device:") {
            return if is_lower_hex(device, 64) {
                Ok(Audience::Device(device.to_owned()))
            } else {
                Err(PrincipalWireError::Malformed)
            };
        }
        if let Some(service) = value.strip_prefix("service:") {
            return ServiceName::parse(service)
                .map(Audience::Service)
                .map_err(|_| PrincipalWireError::Malformed);
        }
        Err(PrincipalWireError::Malformed)
    }

    /// The v1 spelling, as the canonical message writes it.
    pub fn as_str(&self) -> String {
        match self {
            Audience::Workspace => "workspace".to_owned(),
            Audience::Device(device) => format!("device:{device}"),
            Audience::Service(service) => format!("service:{}", service.as_str()),
        }
    }
}

impl Serialize for Audience {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_str())
    }
}

impl<'de> Deserialize<'de> for Audience {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Audience::parse(&value).map_err(serde::de::Error::custom)
    }
}

/// The claims a workspace root signs about one principal.
///
/// Every member is validated by [`PrincipalAssertion::from_value`] on read and by
/// [`PrincipalAssertion::validate`] before a caller signs one. The struct is flat because the wire
/// is flat; the canonical message is built from the struct, so there is one spelling of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PrincipalAssertion {
    /// The shape's version; [`ASSERTION_VERSION`] for a validated value.
    pub v: u8,
    /// The 32-lowercase-hex workspace the principal belongs to.
    pub workspace: String,
    /// The principal's 32-lowercase-hex id (the owner is 32 zeros).
    pub principal: String,
    /// The principal's role in that workspace.
    pub role: Role,
    /// The services this credential narrows to, when it narrows at all.
    ///
    /// Present means default-deny: a named capability or service must be in the list. Absent
    /// means no narrowing. A present list is never empty and never repeats a name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub services: Option<Vec<ServiceName>>,
    /// The workspace grant epoch at mint. `< pin` is stale, `== pin` is current, `> pin` is a
    /// signed fact that may raise the pin.
    pub grant_epoch: u64,
    /// When the workspace root issued this, in Unix milliseconds.
    pub issued_at_ms: u64,
    /// When it stops being valid; at most [`MAX_ASSERTION_TTL_MS`] after `issued_at_ms`.
    pub expires_at_ms: u64,
    /// The door or scope it is for.
    pub audience: Audience,
    /// The workspace policy at mint; it can only restrict.
    pub policy: Policy,
    /// The holder's Ed25519 public key, 64 lowercase hex: the proof must verify against it.
    pub holder: String,
    /// Whether the principal consented to destructive tools. Default false; it is signed.
    pub allow_destructive: bool,
    /// One random 32-hex value per mint, for correlation.
    pub nonce: String,
}

impl PrincipalAssertion {
    /// Read an assertion body, re-applying every rule.
    pub fn from_value(value: &Value) -> Result<PrincipalAssertion, PrincipalWireError> {
        let object = value.as_object().ok_or(PrincipalWireError::Malformed)?;
        let v = version(object, ASSERTION_VERSION)?;
        let workspace = hex_member(object, "workspace", 32)?;
        let principal = hex_member(object, "principal", 32)?;
        let role = match object.get("role") {
            Some(Value::String(role)) => Role::parse(role)?,
            _ => return Err(PrincipalWireError::Malformed),
        };
        let services = match object.get("services") {
            None => None,
            Some(Value::Array(items)) => {
                if items.is_empty() || items.len() > MAX_SERVICES {
                    return Err(PrincipalWireError::Malformed);
                }
                let mut names = Vec::with_capacity(items.len());
                for item in items {
                    let name = match item {
                        Value::String(text) => {
                            ServiceName::parse(text).map_err(|_| PrincipalWireError::Malformed)?
                        }
                        _ => return Err(PrincipalWireError::Malformed),
                    };
                    if names.contains(&name) {
                        return Err(PrincipalWireError::Malformed);
                    }
                    names.push(name);
                }
                Some(names)
            }
            _ => return Err(PrincipalWireError::Malformed),
        };
        let grant_epoch = u64_member(object, "grant_epoch")?;
        let issued_at_ms = u64_member(object, "issued_at_ms")?;
        let expires_at_ms = u64_member(object, "expires_at_ms")?;
        let audience = match object.get("audience") {
            Some(Value::String(audience)) => Audience::parse(audience)?,
            _ => return Err(PrincipalWireError::Malformed),
        };
        let policy = match object.get("policy") {
            Some(Value::String(policy)) => Policy::parse(policy)?,
            _ => return Err(PrincipalWireError::Malformed),
        };
        let holder = hex_member(object, "holder", 64)?;
        let allow_destructive = match object.get("allow_destructive") {
            Some(Value::Bool(flag)) => *flag,
            _ => return Err(PrincipalWireError::Malformed),
        };
        let nonce = hex_member(object, "nonce", 32)?;
        let assertion = PrincipalAssertion {
            v,
            workspace,
            principal,
            role,
            services,
            grant_epoch,
            issued_at_ms,
            expires_at_ms,
            audience,
            policy,
            holder,
            allow_destructive,
            nonce,
        };
        assertion.validate()?;
        Ok(assertion)
    }

    /// Re-check every rule that is not carried by a type. Call it before signing a value built
    /// from fields rather than read from the wire.
    pub fn validate(&self) -> Result<(), PrincipalWireError> {
        if self.v != ASSERTION_VERSION {
            return Err(PrincipalWireError::UnsupportedVersion);
        }
        if !is_lower_hex(&self.workspace, 32)
            || !is_lower_hex(&self.principal, 32)
            || !is_lower_hex(&self.holder, 64)
            || !is_lower_hex(&self.nonce, 32)
        {
            return Err(PrincipalWireError::Malformed);
        }
        if self.grant_epoch == 0 {
            return Err(PrincipalWireError::Malformed);
        }
        if self.issued_at_ms >= self.expires_at_ms {
            return Err(PrincipalWireError::Malformed);
        }
        if self.expires_at_ms - self.issued_at_ms > MAX_ASSERTION_TTL_MS {
            return Err(PrincipalWireError::Malformed);
        }
        if let Some(services) = &self.services {
            if services.is_empty() || services.len() > MAX_SERVICES {
                return Err(PrincipalWireError::Malformed);
            }
            let unique: BTreeSet<&ServiceName> = services.iter().collect();
            if unique.len() != services.len() {
                return Err(PrincipalWireError::Malformed);
            }
        }
        Ok(())
    }

    /// Whether this build knows the shape's version.
    pub fn understood(&self) -> bool {
        self.v == ASSERTION_VERSION
    }

    /// The exact bytes the workspace root signs: one field per line, no trailing newline.
    ///
    /// The `services` line is always written - empty when the claim is absent - so no claim can
    /// be moved across a line boundary into another field.
    pub fn canonical_message(&self) -> String {
        let services = self
            .services
            .as_ref()
            .map(|services| {
                services
                    .iter()
                    .map(ServiceName::as_str)
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        format!(
            "principal-assertion\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            self.v,
            self.workspace,
            self.principal,
            self.role.as_str(),
            services,
            self.grant_epoch,
            self.issued_at_ms,
            self.expires_at_ms,
            self.audience.as_str(),
            self.policy.as_str(),
            self.holder,
            self.allow_destructive,
            self.nonce,
        )
    }

    /// This assertion as the JSON value the wire carries.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("a wire shape")
    }
}

impl<'de> Deserialize<'de> for PrincipalAssertion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        PrincipalAssertion::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// An assertion and the workspace root's signature over its canonical message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AssertionEnvelope {
    /// The signed claims.
    pub assertion: PrincipalAssertion,
    /// 128 lowercase hex characters.
    pub signature: String,
}

impl AssertionEnvelope {
    /// Read an envelope, re-applying body and signature validation.
    pub fn from_value(value: &Value) -> Result<AssertionEnvelope, PrincipalWireError> {
        let object = value.as_object().ok_or(PrincipalWireError::Malformed)?;
        let assertion = PrincipalAssertion::from_value(
            object
                .get("assertion")
                .ok_or(PrincipalWireError::Malformed)?,
        )?;
        let signature = match object.get("signature") {
            Some(Value::String(text)) if is_lower_hex(text, 128) => text.clone(),
            _ => return Err(PrincipalWireError::BadSignature),
        };
        Ok(AssertionEnvelope {
            assertion,
            signature,
        })
    }

    /// The signed bytes, delegated to the body.
    pub fn canonical_message(&self) -> String {
        self.assertion.canonical_message()
    }

    /// This envelope as the JSON value the wire carries.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("a wire shape")
    }
}

impl<'de> Deserialize<'de> for AssertionEnvelope {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        AssertionEnvelope::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// The holder's proof that it holds the key the assertion names, bound to one request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HolderProof {
    /// The shape's version; [`PROOF_VERSION`] for a validated value.
    pub v: u8,
    /// 64 lowercase hex: the hash of the assertion this proof is for.
    pub assertion_hash: String,
    /// A fresh 32-hex value per presentation; replay protection keys on it.
    pub nonce: String,
    /// When the holder made this proof, in Unix milliseconds.
    pub issued_at_ms: u64,
    /// The door it is for: `mcp:<64 hex>`, `panel:<64 hex>`, `ops:<64 hex>` or `page:<32 hex>`.
    pub target: String,
    /// 64 lowercase hex: the hash binding the proof to one request.
    pub request_hash: String,
}

/// Whether `target` is one of the four v1 door spellings.
fn is_proof_target(value: &str) -> bool {
    let Some((door, id)) = value.split_once(':') else {
        return false;
    };
    match door {
        "mcp" | "panel" | "ops" => is_lower_hex(id, 64),
        "page" => is_lower_hex(id, 32),
        _ => false,
    }
}

impl HolderProof {
    /// Read a proof body, re-applying every rule.
    pub fn from_value(value: &Value) -> Result<HolderProof, PrincipalWireError> {
        let object = value.as_object().ok_or(PrincipalWireError::Malformed)?;
        let v = version(object, PROOF_VERSION)?;
        let assertion_hash = hex_member(object, "assertion_hash", 64)?;
        let nonce = hex_member(object, "nonce", 32)?;
        let issued_at_ms = u64_member(object, "issued_at_ms")?;
        let target = match object.get("target") {
            Some(Value::String(target)) if is_proof_target(target) => target.clone(),
            _ => return Err(PrincipalWireError::Malformed),
        };
        let request_hash = hex_member(object, "request_hash", 64)?;
        let proof = HolderProof {
            v,
            assertion_hash,
            nonce,
            issued_at_ms,
            target,
            request_hash,
        };
        proof.validate()?;
        Ok(proof)
    }

    /// Re-check every rule that is not carried by a type.
    pub fn validate(&self) -> Result<(), PrincipalWireError> {
        if self.v != PROOF_VERSION {
            return Err(PrincipalWireError::UnsupportedVersion);
        }
        if !is_lower_hex(&self.assertion_hash, 64)
            || !is_lower_hex(&self.nonce, 32)
            || !is_lower_hex(&self.request_hash, 64)
            || !is_proof_target(&self.target)
        {
            return Err(PrincipalWireError::Malformed);
        }
        Ok(())
    }

    /// Whether this build knows the shape's version.
    pub fn understood(&self) -> bool {
        self.v == PROOF_VERSION
    }

    /// The exact bytes the holder key signs: one field per line, no trailing newline.
    pub fn canonical_message(&self) -> String {
        format!(
            "holder-proof\n{}\n{}\n{}\n{}\n{}\n{}",
            self.v,
            self.assertion_hash,
            self.nonce,
            self.issued_at_ms,
            self.target,
            self.request_hash,
        )
    }

    /// This proof as the JSON value the wire carries.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("a wire shape")
    }
}

impl<'de> Deserialize<'de> for HolderProof {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        HolderProof::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// A holder proof and the holder key's signature over its canonical message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProofEnvelope {
    /// The signed proof.
    pub proof: HolderProof,
    /// 128 lowercase hex characters.
    pub signature: String,
}

impl ProofEnvelope {
    /// Read an envelope, re-applying body and signature validation.
    pub fn from_value(value: &Value) -> Result<ProofEnvelope, PrincipalWireError> {
        let object = value.as_object().ok_or(PrincipalWireError::Malformed)?;
        let proof =
            HolderProof::from_value(object.get("proof").ok_or(PrincipalWireError::Malformed)?)?;
        let signature = match object.get("signature") {
            Some(Value::String(text)) if is_lower_hex(text, 128) => text.clone(),
            _ => return Err(PrincipalWireError::BadSignature),
        };
        Ok(ProofEnvelope { proof, signature })
    }

    /// The signed bytes, delegated to the body.
    pub fn canonical_message(&self) -> String {
        self.proof.canonical_message()
    }

    /// This envelope as the JSON value the wire carries.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("a wire shape")
    }
}

impl<'de> Deserialize<'de> for ProofEnvelope {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        ProofEnvelope::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// Both halves a caller presents: the assertion it was given and the proof it made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PrincipalCredential {
    /// The identity, signed by the workspace root.
    pub assertion: AssertionEnvelope,
    /// Possession of the holder key, signed by the holder.
    pub proof: ProofEnvelope,
}

impl PrincipalCredential {
    /// Read a credential, re-applying both halves and the wire's size bound.
    pub fn from_value(value: &Value) -> Result<PrincipalCredential, PrincipalWireError> {
        let object = value.as_object().ok_or(PrincipalWireError::Malformed)?;
        let assertion = AssertionEnvelope::from_value(
            object
                .get("assertion")
                .ok_or(PrincipalWireError::Malformed)?,
        )?;
        let proof =
            ProofEnvelope::from_value(object.get("proof").ok_or(PrincipalWireError::Malformed)?)?;
        let credential = PrincipalCredential { assertion, proof };
        let bytes = serde_json::to_string(&credential)
            .map_err(|_| PrincipalWireError::Malformed)?
            .len();
        if bytes > MAX_CREDENTIAL_BYTES {
            return Err(PrincipalWireError::Malformed);
        }
        Ok(credential)
    }

    /// This credential as the JSON value the wire carries.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("a wire shape")
    }
}

impl<'de> Deserialize<'de> for PrincipalCredential {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        PrincipalCredential::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// The one authority a frame or request may carry: a principal credential, or today's grant or
/// token.
///
/// Dual-read is *either* shape or the other. A value carrying two of them is `Malformed` - never
/// "the first one wins" - so a frame cannot be authorized twice by two different readers.
#[derive(Clone, Debug)]
pub enum AuthorityCredential {
    /// The portable principal identity. Boxed: it is the largest variant by far.
    Principal(Box<PrincipalCredential>),
    /// Today's console-signed capability grant, unchanged.
    Grant(GrantEnvelope),
    /// Today's permanent-token scope, unchanged.
    Token(TokenScope),
}

impl AuthorityCredential {
    /// Read the authority members of a frame-like object: at most one of `principal`, `grant`,
    /// `token`. `Ok(None)` is a frame that carries none.
    pub fn from_value(value: &Value) -> Result<Option<AuthorityCredential>, PrincipalWireError> {
        let object = value.as_object().ok_or(PrincipalWireError::Malformed)?;
        let present = ["principal", "grant", "token"]
            .iter()
            .filter(|member| object.contains_key(**member))
            .count();
        if present > 1 {
            return Err(PrincipalWireError::Malformed);
        }
        if let Some(principal) = object.get("principal") {
            return PrincipalCredential::from_value(principal)
                .map(|credential| Some(AuthorityCredential::Principal(Box::new(credential))));
        }
        if let Some(grant) = object.get("grant") {
            return serde_json::from_value::<GrantEnvelope>(grant.clone())
                .map(|grant| Some(AuthorityCredential::Grant(grant)))
                .map_err(|_| PrincipalWireError::Malformed);
        }
        if let Some(token) = object.get("token") {
            return serde_json::from_value::<TokenScope>(token.clone())
                .map(|token| Some(AuthorityCredential::Token(token)))
                .map_err(|_| PrincipalWireError::Malformed);
        }
        Ok(None)
    }
}

/// The canonical JSON both ends of a holder proof hash: object keys sorted, no whitespace.
///
/// Two writers must agree on the bytes or every proof fails verification, so the rule is stated
/// here rather than left to a serializer's defaults:
///
/// * object members are ordered by key, compared as UTF-8 bytes (ASCII keys, the only ones this
///   wire has, compare identically in JavaScript);
/// * arrays keep their order - they are data, not sets;
/// * no whitespace is written;
/// * scalars use serde_json's spelling. Integers are exact; a proof should carry no floats,
///   because JSON has no single spelling for them across languages.
pub fn canonical_json(value: Value) -> String {
    sorted(value).to_string()
}

fn sorted(value: Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut keys: Vec<String> = object.keys().cloned().collect();
            keys.sort();
            let mut ordered = Map::new();
            for key in keys {
                let member = object.get(&key).cloned().expect("a key from this object");
                ordered.insert(key, sorted(member));
            }
            Value::Object(ordered)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        scalar => scalar,
    }
}
