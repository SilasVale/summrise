//! The bearer reader the denial log still uses, and the wire-valid credential fixtures.
//!
//! The console's MCP transports and their protocol/tool helpers retired in S5 P3; the doors now
//! live on the hub entry. What remains here is `bearer_value` (the denial log fingerprints the
//! presented credential on the failure path) and the test fixture module.

use axum::http::{header, HeaderMap};

/// The credential in `Authorization: Bearer …`.
///
/// The denial log reads it on the failure path only, to fingerprint the presented value.
pub(crate) fn bearer_value(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    Some(token.trim())
}

#[cfg(test)]
pub(crate) mod test_support {
    //! Wire-valid C1 fixtures shared by this crate's unit tests.

    use serde_json::json;
    use summrise_protocol::PrincipalCredential;

    /// A credential whose assertion names `holder` as its holder key.
    ///
    /// The signatures are well-formed hex, not valid signatures: the console never verifies a
    /// credential (it has no workspace pin), so a fixture only has to be a shape every wire reader
    /// accepts. The device-side tests sign real credentials against the real verifier.
    pub(crate) fn credential(holder: &str) -> PrincipalCredential {
        let value = json!({
            "assertion": {
                "assertion": {
                    "v": 1,
                    "workspace": "11".repeat(16),
                    "principal": "00".repeat(16),
                    "role": "operator",
                    "grant_epoch": 3,
                    "issued_at_ms": 1_000,
                    "expires_at_ms": 2_000,
                    "audience": "workspace",
                    "policy": "open",
                    "holder": holder,
                    "allow_destructive": false,
                    "nonce": "22".repeat(16),
                },
                "signature": "33".repeat(64),
            },
            "proof": {
                "proof": {
                    "v": 1,
                    "assertion_hash": "44".repeat(32),
                    "nonce": "55".repeat(16),
                    "issued_at_ms": 1_500,
                    "target": format!("mcp:{}", "66".repeat(32)),
                    "request_hash": "77".repeat(32),
                },
                "signature": "88".repeat(64),
            },
        });
        PrincipalCredential::from_value(&value).expect("the fixture is a wire-valid credential")
    }
}
