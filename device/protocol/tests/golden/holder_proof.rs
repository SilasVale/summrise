//! The principal section's tail: signature confusion, one authority credential per frame, and the
//! closed wire-error set.
//!
//! The fifth cluster carved out of `tests/golden.rs`; the assertions are verbatim.

use serde_json::Value;
use summrise_protocol::{
    AuthorityCredential, PrincipalCredential, PrincipalWireError, MAX_CREDENTIAL_BYTES,
    MAX_SERVICES,
};

use super::principal::{assertion_fixture, assertion_from, hex, proof_fixture, ASSERT_DEVICE};

#[test]
fn an_assertion_signature_does_not_verify_as_a_grant() {
    use ed25519_dalek::{Signer, SigningKey};
    use summrise_core::grant::{canonical_message as grant_message, verify, Grant, SignatureError};

    let key = SigningKey::from_bytes(&[0x22; 32]);
    let assertion = assertion_from(&assertion_fixture());
    let assertion_signature = key.sign(assertion.canonical_message().as_bytes());
    let signature = hex(&assertion_signature.to_bytes());

    // A grant whose members are the assertion's claims, as a confused reader might map them.
    let grant: Grant = serde_json::from_value(serde_json::json!({
        "device_id": assertion.workspace,
        "tools": ["files.read", "terminal.create"],
        "expires_at_ms": assertion.expires_at_ms,
        "allow_destructive": assertion.allow_destructive,
        "nonce": assertion.nonce,
        "grant_epoch": assertion.grant_epoch,
    }))
    .expect("a grant");

    assert_ne!(
        assertion.canonical_message(),
        grant_message(&grant),
        "the two documents are distinct before any signature is checked"
    );
    assert_eq!(
        verify(&grant, &signature, &key.verifying_key()),
        Err(SignatureError::BadSignature),
        "a signature over a principal assertion is not a grant signature"
    );

    // The positive control: the same key does verify a real grant signature, so the refusal above
    // is the document, not a broken key.
    let grant_signature = key.sign(grant_message(&grant).as_bytes());
    assert_eq!(
        verify(
            &grant,
            &hex(&grant_signature.to_bytes()),
            &key.verifying_key()
        ),
        Ok(()),
        "the grant verifier works for a grant"
    );
}

#[test]
fn one_authority_credential_per_frame_and_never_two() {
    let credential = serde_json::json!({
        "assertion": assertion_fixture(),
        "proof": proof_fixture(),
    });
    let grant = serde_json::json!({
        "grant": {
            "device_id": ASSERT_DEVICE,
            "tools": ["files.read"],
            "expires_at_ms": 1_700_000_000_000u64,
            "allow_destructive": false,
        },
        "signature": "ab".repeat(64),
    });
    let token = serde_json::json!({
        "token_id": "tok-1",
        "device_id": "ab12",
        "scopes": ["files.read"],
        "allow_destructive": false,
    });

    assert!(
        matches!(
            AuthorityCredential::from_value(&serde_json::json!({ "id": 1 })),
            Ok(None)
        ),
        "no authority member is not an error"
    );
    assert!(matches!(
        AuthorityCredential::from_value(&serde_json::json!({ "principal": credential })),
        Ok(Some(AuthorityCredential::Principal(_)))
    ));
    assert!(matches!(
        AuthorityCredential::from_value(&serde_json::json!({ "grant": grant })),
        Ok(Some(AuthorityCredential::Grant(_)))
    ));
    assert!(matches!(
        AuthorityCredential::from_value(&serde_json::json!({ "token": token })),
        Ok(Some(AuthorityCredential::Token(_)))
    ));

    for (why, value) in [
        (
            "an assertion and a grant never share a frame",
            serde_json::json!({ "principal": credential, "grant": grant }),
        ),
        (
            "an assertion and a token never share a frame",
            serde_json::json!({ "principal": credential, "token": token }),
        ),
        (
            "a grant and a token never share a frame",
            serde_json::json!({ "grant": grant, "token": token }),
        ),
    ] {
        assert!(
            matches!(
                AuthorityCredential::from_value(&value),
                Err(PrincipalWireError::Malformed)
            ),
            "{why}"
        );
    }

    // A credential larger than the wire cap is refused even when every member validates.
    let mut oversized = credential.clone();
    oversized["assertion"]["assertion"]["services"] = Value::Array(
        (0..MAX_SERVICES)
            .map(|n| Value::String(format!("s{n:03}.{}", "a".repeat(59))))
            .collect(),
    );
    let parsed = PrincipalCredential::from_value(&oversized);
    assert_eq!(
        parsed,
        Err(PrincipalWireError::Malformed),
        "more than {MAX_CREDENTIAL_BYTES} bytes is not a credential"
    );
}

#[test]
fn the_wire_error_set_is_closed_and_fieldless() {
    let all = [
        PrincipalWireError::UnsupportedVersion,
        PrincipalWireError::Malformed,
        PrincipalWireError::BadSignature,
    ];
    for (index, left) in all.iter().enumerate() {
        for right in &all[index + 1..] {
            assert_ne!(
                left.to_string(),
                right.to_string(),
                "each variant names one distinct refusal"
            );
        }
        // Fieldless: one value per variant, copied freely, compared by value.
        let copied = *left;
        assert_eq!(copied, *left);
    }
}
