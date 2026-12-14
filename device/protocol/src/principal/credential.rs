//! The authority credential a principal frame carries: the principal credential, and either
//! a grant envelope or a token scope - exactly one authority credential per frame.
//!
//! Split from `principal.rs` (third cut). `super::*` brings the parent imports and the
//! wire vocabulary.

use super::*;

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
