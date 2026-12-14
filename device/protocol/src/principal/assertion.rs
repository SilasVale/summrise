//! The principal assertion and its envelope: the identity fact itself, and the frame that
//! carries it with its authority credential.
//!
//! Split from `principal.rs` (first cut). `super::*` brings the parent imports and the
//! wire vocabulary.

use super::*;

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
