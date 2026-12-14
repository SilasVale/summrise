//! The holder proof and its envelope: the signature a caller makes over the target it names,
//! and the frame that carries it.
//!
//! Split from `principal.rs` (second cut). `super::*` brings the parent imports and the
//! wire vocabulary.

use super::*;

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
