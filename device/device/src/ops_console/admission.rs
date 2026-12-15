//! Console grant and principal admission for the device's ops doors.
//!
//! Moved verbatim out of `ops_console.rs`; every public item is re-exported from the parent so
//! `crate::ops_console::…` paths keep resolving.

use axum::http::HeaderMap;
use ed25519_dalek::VerifyingKey;
use serde_json::Value;
use summrise_core::grant::{self, GrantEnvelope, CLOCK_SKEW_MS};
use summrise_protocol::{PrincipalCredential, SubkeyCertificate};

use super::{
    CONSOLE_GRANT_HEADER, MAX_CREDENTIAL_HEADER_BYTES, MAX_GRANT_HEADER_BYTES, OPS_FRAMES_TOOL,
    PRINCIPAL_CREDENTIAL_HEADER,
};
use crate::remote::NonceLog;

/// What the device knows about the console when it verifies a frame grant.
#[derive(Clone, Default)]
pub(crate) struct ConsoleAuth {
    /// This device's registered id (the identity public key, hex), or `None` when it has no
    /// identity file yet: a grant can then name no device this process is.
    pub(crate) device_id: Option<String>,
    /// The console's pinned public key, or `None` when the build pins no usable key.
    pub(crate) key: Option<VerifyingKey>,
    /// The grant nonces this device has already admitted, shared with the MCP service so one
    /// consent is one use whichever transport presented it.
    pub(crate) nonces: NonceLog,
    /// `SUMMRISE_C1_VERIFY=1`: read the principal header instead of ignoring it.
    pub(crate) c1_verify: bool,
    /// The holder proofs admitted here, shared with the MCP and mesh doors.
    pub(crate) principal_replay: crate::principal::ReplayLog,
}

/// Why a console grant was refused. Closed set: the names may be audited, the header never is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The header is absent, repeated, not ASCII, oversized, or not a grant envelope.
    Malformed,
    /// This build pins no console key; a grant cannot be verified, so it is refused.
    NoKey,
    /// The request carries no grant header.
    NoGrant,
    /// The signature is absent, malformed, or not the pinned console key's.
    BadSignature,
    /// The grant is authentic but names a different device (or this device has no id).
    DeviceMismatch,
    /// The grant is authentic but has expired, even allowing for clock skew.
    Expired,
    /// The grant is authentic and live, but does not cover `browser.cast`.
    ToolNotCovered,
    /// The grant is authentic and live, and this device has already admitted it.
    Replay,
    /// The grant predates the epoch this device pinned from a signed control fact.
    StaleEpoch,
    /// The grant's epoch equals the pin, but no signed fact has confirmed that pin yet.
    EpochUnconfirmed,
    /// The grant is epoch-bearing and older than the one maximum credential age allows.
    CredentialAge,
    /// The principal credential was refused; only its closed code may escape.
    PrincipalDenied(&'static str),
}

/// What one header door admitted: the legacy grant, or a verified principal.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Admission {
    Legacy,
    Principal(crate::principal::AdmittedPrincipal),
}

/// Verify the grant on one `/ops/frames` request, or say why not. Flag off is today's path.
///
/// The legacy test entry point: it has no principal door, so the binding it passes is never read.
/// Production doors call [`authorize_with_principal`] with the request they serve.
#[cfg(test)]
pub(crate) fn authorize(
    headers: &HeaderMap,
    auth: &ConsoleAuth,
    now_ms: u64,
) -> Result<(), Refusal> {
    authorize_with_principal(
        headers,
        auth,
        now_ms,
        None,
        &crate::principal::RequestBinding::WsOpen("/ops/frames"),
    )
    .map(|_| ())
}

/// The C1 dual-read: one authority per request, assertion first, then today's grant header.
///
/// The order is [`crate::remote::admit`]'s: the signature first, because nothing in the grant is
/// believed before the bytes are the console's; then the device it names; then its expiry; then the
/// tool; and last the nonce, which is only meaningful once the grant is authentic and live.
///
/// `request` is the call this door is serving (the ops handshake's path, or a page API call's
/// method, path and body): the assertion is verified against it, so a proof for another call is
/// refused inside the same one pass. A door never passes a hash it computed itself.
pub(crate) fn authorize_with_principal(
    headers: &HeaderMap,
    auth: &ConsoleAuth,
    now_ms: u64,
    principal: Option<&crate::remote::PrincipalDoor<'_>>,
    request: &crate::principal::RequestBinding<'_>,
) -> Result<Admission, Refusal> {
    let mut values = headers.get_all(PRINCIPAL_CREDENTIAL_HEADER).iter();
    if let Some(value) = values.next() {
        if values.next().is_some() {
            return Err(Refusal::PrincipalDenied("malformed"));
        }
        let (Some(door), true) = (principal, auth.c1_verify) else {
            return authorize_legacy(
                headers,
                auth,
                now_ms,
                crate::remote::c4_max_age_enabled(),
                crate::remote::c4_epoch_confirm_enabled(),
            )
            .map(|()| Admission::Legacy);
        };
        if headers.contains_key(CONSOLE_GRANT_HEADER) {
            return Err(Refusal::PrincipalDenied("malformed"));
        }
        let text = value
            .to_str()
            .map_err(|_| Refusal::PrincipalDenied("malformed"))?;
        if text.len() > MAX_CREDENTIAL_HEADER_BYTES {
            return Err(Refusal::PrincipalDenied("malformed"));
        }
        let body: Value =
            serde_json::from_str(text).map_err(|_| Refusal::PrincipalDenied("malformed"))?;
        let credential = PrincipalCredential::from_value(&body)
            .map_err(|error| Refusal::PrincipalDenied(error_code(error)))?;
        // The epoch subkey certificate rides as an optional sibling member of the credential
        // document, exactly as the browser entry reads it: `PrincipalCredential::from_value`
        // reads only its own members and ignores it, so the credential wire is unchanged and
        // a root-signed assertion simply sends none. A sibling that is present but not a
        // certificate shape is malformed here, at the parse layer; a well-shaped but broken
        // chain is the door's closed `bad_signature`, never a root fallback.
        let certificate = match body.get("subkey") {
            None => None,
            Some(value) => Some(
                SubkeyCertificate::from_value(value)
                    .map_err(|_| Refusal::PrincipalDenied("malformed"))?,
            ),
        };
        let admitted = crate::remote::admit_principal(
            &credential,
            certificate.as_ref(),
            door,
            request,
            now_ms as i64,
        )
        .map_err(|refusal| match refusal {
            crate::remote::GrantRefusal::PrincipalDenied(code) => Refusal::PrincipalDenied(code),
            _ => Refusal::PrincipalDenied("malformed"),
        })?;
        return Ok(Admission::Principal(admitted));
    }
    authorize_legacy(
        headers,
        auth,
        now_ms,
        crate::remote::c4_max_age_enabled(),
        crate::remote::c4_epoch_confirm_enabled(),
    )
    .map(|()| Admission::Legacy)
}

fn error_code(error: summrise_protocol::PrincipalWireError) -> &'static str {
    use summrise_protocol::PrincipalWireError;
    match error {
        PrincipalWireError::UnsupportedVersion => "unsupported_version",
        _ => "malformed",
    }
}

/// The key one legacy grant's signature is checked with.
///
/// No sibling certificate is today's path: the pinned root itself, exactly as before. A
/// sibling is believed only after its chain verifies against that pin for the grant's own
/// epoch (root signature, process floor, epoch equality, expiry - the protocol's order,
/// supplied the entry trust's process floor), and then it is its subkey - never both. A
/// sibling that is present but malformed or unchained is a bad signature, never a silent root
/// fallback: the console chose subkey minting for this grant, so the root signature alone
/// proves nothing about it.
fn document_key(
    root: &VerifyingKey,
    sibling: Option<&Value>,
    signed_epoch: u64,
    now_ms: u64,
) -> Result<VerifyingKey, Refusal> {
    let trust = crate::entry::subkey::SubkeyTrust::from_process(*root);
    let certificate = match sibling {
        None => None,
        Some(value) => {
            Some(SubkeyCertificate::from_value(value).map_err(|_| Refusal::BadSignature)?)
        }
    };
    trust
        .assertion_key(certificate.as_ref(), signed_epoch, now_ms)
        .map_err(|_| Refusal::BadSignature)
}

fn authorize_legacy(
    headers: &HeaderMap,
    auth: &ConsoleAuth,
    now_ms: u64,
    enforce_max_age: bool,
    enforce_confirm: bool,
) -> Result<(), Refusal> {
    let mut values = headers.get_all(CONSOLE_GRANT_HEADER).iter();
    let Some(value) = values.next() else {
        return Err(Refusal::NoGrant);
    };
    // Exactly one value: a repeated header is ambiguous, and a proxy that appended one must not
    // turn into "the last one wins".
    if values.next().is_some() {
        return Err(Refusal::Malformed);
    }
    // `to_str` is also the ASCII check: a header value with a non-visible byte is not a grant.
    let text = value.to_str().map_err(|_| Refusal::Malformed)?;
    if text.len() > MAX_GRANT_HEADER_BYTES {
        return Err(Refusal::Malformed);
    }
    // The header value is read as a document first: the envelope fields the signature covers,
    // plus, when the console mints with an epoch subkey, its root-signed certificate as a
    // sibling member beside them. The envelope parse ignores the sibling; the sibling is
    // judged below, after the fail-closed key check.
    let value: Value = serde_json::from_str(text).map_err(|_| Refusal::Malformed)?;
    let envelope: GrantEnvelope =
        serde_json::from_value(value.clone()).map_err(|_| Refusal::Malformed)?;

    // Fail closed: unlike the MCP channel, this route has an alternative credential (the panel
    // token), so an unpinned build must not fall back to trusting the transport.
    let Some(key) = auth.key.as_ref() else {
        return Err(Refusal::NoKey);
    };
    let Some(device_id) = auth.device_id.as_deref() else {
        return Err(Refusal::DeviceMismatch);
    };

    let signing_key = document_key(key, value.get("subkey"), envelope.grant.grant_epoch, now_ms)?;
    grant::verify(&envelope.grant, &envelope.signature, &signing_key)
        .map_err(|_| Refusal::BadSignature)?;
    crate::node::admit_credential_epoch(envelope.grant.grant_epoch, enforce_confirm, now_ms)
        .map_err(|refusal| match refusal {
            crate::node::EpochRefusal::Stale => Refusal::StaleEpoch,
            crate::node::EpochRefusal::Unconfirmed => Refusal::EpochUnconfirmed,
        })?;
    crate::remote::admit_max_age_with(
        envelope.grant.grant_epoch,
        envelope.grant.expires_at_ms.saturating_sub(now_ms),
        enforce_max_age,
    )
    .map_err(|_| Refusal::CredentialAge)?;
    if envelope.grant.device_id != device_id {
        return Err(Refusal::DeviceMismatch);
    }
    // The console signs an expiry from its clock and the device reads it with another: the same
    // five-minute allowance `remote::admit` gives means a grant may run slightly past its stated
    // expiry, and never longer than that.
    let now = i64::try_from(now_ms).unwrap_or(i64::MAX);
    let expires_at = i64::try_from(envelope.grant.expires_at_ms).unwrap_or(i64::MAX);
    if now.saturating_sub(CLOCK_SKEW_MS) >= expires_at {
        return Err(Refusal::Expired);
    }
    if !envelope
        .grant
        .tools
        .iter()
        .any(|tool| tool == OPS_FRAMES_TOOL)
    {
        return Err(Refusal::ToolNotCovered);
    }
    // A grant with an empty nonce came from a console that predates the field; the MCP path admits
    // it for rolling-update compatibility, and this route does the same rather than invent a
    // second rule. The console always signs a nonce today.
    if !envelope.grant.nonce.is_empty()
        && !auth
            .nonces
            .first_use(&envelope.grant.nonce, envelope.grant.expires_at_ms, now)
    {
        return Err(Refusal::Replay);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};
    use summrise_core::grant::{canonical_message, Grant};

    use super::*;

    const SEED: [u8; 32] = [0x51; 32];
    const NOW: u64 = 1_700_000_000_000;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn device_id() -> String {
        "ab".repeat(32)
    }

    fn key() -> SigningKey {
        SigningKey::from_bytes(&SEED)
    }

    fn grant(expires_at_ms: u64, tools: &[&str], nonce: &str) -> Grant {
        Grant {
            device_id: device_id(),
            tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
            expires_at_ms,
            allow_destructive: false,
            nonce: nonce.to_owned(),
            grant_epoch: 0,
        }
    }

    fn envelope(grant: &Grant, signer: &SigningKey) -> String {
        let signature = signer.sign(canonical_message(grant).as_bytes());
        serde_json::to_string(&GrantEnvelope {
            grant: grant.clone(),
            signature: hex(&signature.to_bytes()),
        })
        .expect("a grant envelope")
    }

    const SUBKEY_SEED: [u8; 32] = [0x52; 32];

    fn subkey_key() -> SigningKey {
        SigningKey::from_bytes(&SUBKEY_SEED)
    }

    fn certificate(epoch: u64, issued_at_ms: u64) -> SubkeyCertificate {
        summrise_protocol::sign_subkey(&key(), epoch, &subkey_key().verifying_key(), issued_at_ms)
    }

    /// The header value as the console builds it: the envelope fields plus, when `sibling`
    /// is given, the certificate beside them in the one value.
    fn envelope_with_sibling(grant: &Grant, signer: &SigningKey, sibling: Option<Value>) -> String {
        let signature = signer.sign(canonical_message(grant).as_bytes());
        let mut value = serde_json::to_value(&GrantEnvelope {
            grant: grant.clone(),
            signature: hex(&signature.to_bytes()),
        })
        .expect("an envelope value");
        if let Some(sibling) = sibling {
            value
                .as_object_mut()
                .expect("an envelope object")
                .insert("subkey".to_owned(), sibling);
        }
        serde_json::to_string(&value).expect("a header value")
    }

    fn headers(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONSOLE_GRANT_HEADER,
            value.parse().expect("a valid header value"),
        );
        headers
    }

    fn auth() -> ConsoleAuth {
        ConsoleAuth {
            device_id: Some(device_id()),
            key: Some(key().verifying_key()),
            nonces: NonceLog::new(),
            c1_verify: false,
            principal_replay: crate::principal::ReplayLog::new(),
        }
    }

    fn valid() -> String {
        envelope(
            &grant(NOW + 60_000, &["browser.cast"], &"11".repeat(16)),
            &key(),
        )
    }

    #[test]
    fn a_live_grant_for_this_device_and_tool_is_admitted() {
        assert_eq!(authorize(&headers(&valid()), &auth(), NOW), Ok(()));
    }

    #[test]
    fn a_missing_repeated_oversized_or_malformed_header_is_refused() {
        assert_eq!(
            authorize(&HeaderMap::new(), &auth(), NOW),
            Err(Refusal::NoGrant)
        );

        let mut repeated = headers(&valid());
        repeated.append(
            CONSOLE_GRANT_HEADER,
            valid().parse().expect("a valid header value"),
        );
        assert_eq!(authorize(&repeated, &auth(), NOW), Err(Refusal::Malformed));

        let oversized = format!("{{\"pad\":\"{}\"}}", "x".repeat(MAX_GRANT_HEADER_BYTES));
        assert_eq!(
            authorize(&headers(&oversized), &auth(), NOW),
            Err(Refusal::Malformed)
        );

        for text in ["", "not json", "{}", "[]"] {
            assert_eq!(
                authorize(&headers(text), &auth(), NOW),
                Err(Refusal::Malformed),
                "{text:?}"
            );
        }
    }

    #[test]
    fn an_unpinned_key_refuses_rather_than_trusting_the_transport() {
        let auth = ConsoleAuth {
            key: None,
            ..auth()
        };
        assert_eq!(
            authorize(&headers(&valid()), &auth, NOW),
            Err(Refusal::NoKey)
        );
    }

    #[test]
    fn a_grant_signed_by_another_key_is_refused() {
        let other = SigningKey::from_bytes(&[0x33; 32]);
        let text = envelope(&grant(NOW + 60_000, &["browser.cast"], ""), &other);
        assert_eq!(
            authorize(&headers(&text), &auth(), NOW),
            Err(Refusal::BadSignature)
        );
    }

    #[test]
    fn a_subkey_signed_grant_is_admitted_when_its_certificate_chains_to_the_pin() {
        // The test grants name epoch 0, so the certificate's epoch is 0 too: `admit_epoch`
        // passes epoch 0 without consulting the process-wide pin these tests must not move.
        // The chain equality exercised is the same at any epoch; the console-side test that
        // mints this header signs at epoch 1.
        let cert = certificate(0, NOW);
        let text = envelope_with_sibling(
            &grant(NOW + 60_000, &["browser.cast"], &"33".repeat(16)),
            &subkey_key(),
            Some(cert.to_value()),
        );
        // The carriage round-trips: the sibling in the one header value is the certificate.
        let value: Value = serde_json::from_str(&text).expect("the header value is JSON");
        assert_eq!(
            SubkeyCertificate::from_value(value.get("subkey").expect("the sibling")),
            Ok(cert)
        );
        assert_eq!(authorize(&headers(&text), &auth(), NOW), Ok(()));
    }

    #[test]
    fn a_present_but_broken_certificate_is_a_bad_signature_never_a_root_fallback() {
        let other_root = SigningKey::from_bytes(&[0x53; 32]);
        let foreign =
            summrise_protocol::sign_subkey(&other_root, 0, &subkey_key().verifying_key(), NOW);
        let expired = certificate(0, NOW - summrise_protocol::MAX_SUBKEY_CERT_AGE_MS - 1);
        let cases: Vec<(&str, String)> = vec![
            (
                "another root signed the certificate, grant signed by the subkey",
                envelope_with_sibling(
                    &grant(NOW + 60_000, &["browser.cast"], ""),
                    &subkey_key(),
                    Some(foreign.to_value()),
                ),
            ),
            (
                "another root signed the certificate, grant signed by the root: no fallback",
                envelope_with_sibling(
                    &grant(NOW + 60_000, &["browser.cast"], ""),
                    &key(),
                    Some(foreign.to_value()),
                ),
            ),
            (
                "the certificate names another epoch than the grant",
                envelope_with_sibling(
                    &grant(NOW + 60_000, &["browser.cast"], ""),
                    &subkey_key(),
                    Some(certificate(3, NOW).to_value()),
                ),
            ),
            (
                "the certificate is expired",
                envelope_with_sibling(
                    &grant(NOW + 60_000, &["browser.cast"], ""),
                    &subkey_key(),
                    Some(expired.to_value()),
                ),
            ),
            (
                "the sibling is not a certificate at all",
                envelope_with_sibling(
                    &grant(NOW + 60_000, &["browser.cast"], ""),
                    &subkey_key(),
                    Some(serde_json::json!("subkey")),
                ),
            ),
            (
                "the sibling is a certificate with missing members",
                envelope_with_sibling(
                    &grant(NOW + 60_000, &["browser.cast"], ""),
                    &subkey_key(),
                    Some(serde_json::json!({ "epoch": 0 })),
                ),
            ),
            (
                "a good certificate rides a grant the root signed: checked under the subkey",
                envelope_with_sibling(
                    &grant(NOW + 60_000, &["browser.cast"], ""),
                    &key(),
                    Some(certificate(0, NOW).to_value()),
                ),
            ),
        ];
        for (label, text) in cases {
            assert_eq!(
                authorize(&headers(&text), &auth(), NOW),
                Err(Refusal::BadSignature),
                "{label}"
            );
        }
    }

    #[test]
    fn an_unpinned_key_refuses_before_any_certificate_is_judged() {
        let auth = ConsoleAuth {
            key: None,
            ..auth()
        };
        let chained = envelope_with_sibling(
            &grant(NOW + 60_000, &["browser.cast"], ""),
            &subkey_key(),
            Some(certificate(0, NOW).to_value()),
        );
        assert_eq!(
            authorize(&headers(&chained), &auth, NOW),
            Err(Refusal::NoKey),
            "NoKey precedes certificate handling, good chain or broken"
        );
    }

    #[test]
    fn a_grant_for_another_device_is_refused() {
        let mut other = grant(NOW + 60_000, &["browser.cast"], "");
        other.device_id = "cd".repeat(32);
        let text = envelope(&other, &key());
        assert_eq!(
            authorize(&headers(&text), &auth(), NOW),
            Err(Refusal::DeviceMismatch)
        );

        // A device with no identity yet is no device a grant can name.
        let auth = ConsoleAuth {
            device_id: None,
            ..auth()
        };
        assert_eq!(
            authorize(&headers(&valid()), &auth, NOW),
            Err(Refusal::DeviceMismatch)
        );
    }

    #[test]
    fn expiry_is_read_with_the_same_clock_skew_as_remote_frames() {
        // One millisecond past the five-minute allowance: the device's clock may be ahead of the
        // console's, but not by more than the shared skew.
        let expired = envelope(
            &grant(NOW - CLOCK_SKEW_MS as u64 - 1, &["browser.cast"], ""),
            &key(),
        );
        assert_eq!(
            authorize(&headers(&expired), &auth(), NOW),
            Err(Refusal::Expired)
        );

        // Just inside the allowance: the device's clock may be a little ahead of the console's.
        let within = envelope(
            &grant(NOW - CLOCK_SKEW_MS as u64 + 1, &["browser.cast"], ""),
            &key(),
        );
        assert_eq!(authorize(&headers(&within), &auth(), NOW), Ok(()));

        let exactly = envelope(
            &grant(
                NOW.saturating_sub(CLOCK_SKEW_MS as u64),
                &["browser.cast"],
                "",
            ),
            &key(),
        );
        assert_eq!(
            authorize(&headers(&exactly), &auth(), NOW),
            Err(Refusal::Expired)
        );
    }

    #[test]
    fn a_grant_that_does_not_cover_the_frame_tool_is_refused() {
        let text = envelope(
            &grant(NOW + 60_000, &["files.read", "terminal.create"], ""),
            &key(),
        );
        assert_eq!(
            authorize(&headers(&text), &auth(), NOW),
            Err(Refusal::ToolNotCovered)
        );
    }

    #[test]
    fn the_same_grant_is_admitted_once() {
        let auth = auth();
        let text = valid();
        assert_eq!(authorize(&headers(&text), &auth, NOW), Ok(()));
        assert_eq!(
            authorize(&headers(&text), &auth, NOW),
            Err(Refusal::Replay),
            "one consent must be one side effect"
        );
    }

    #[test]
    fn a_nonce_reused_by_a_new_grant_is_a_new_grant() {
        let auth = auth();
        let nonce = "22".repeat(16);
        let first = envelope(&grant(NOW + 60_000, &["browser.cast"], &nonce), &key());
        // The same nonce with a different expiry is a different signed grant, but the nonce is
        // what the log remembers; after the first grant's expiry the entry is pruned.
        assert_eq!(authorize(&headers(&first), &auth, NOW), Ok(()));
        let later = envelope(&grant(NOW + 600_000, &["browser.cast"], &nonce), &key());
        assert_eq!(
            authorize(&headers(&later), &auth, NOW + 61_000 + CLOCK_SKEW_MS as u64),
            Ok(()),
            "the first grant's nonce entry is pruned once it can no longer run"
        );
    }

    #[test]
    fn a_grant_with_an_empty_nonce_is_admitted_as_a_rolling_update() {
        let auth = auth();
        let text = envelope(&grant(NOW + 60_000, &["browser.cast"], ""), &key());
        assert_eq!(authorize(&headers(&text), &auth, NOW), Ok(()));
        assert_eq!(authorize(&headers(&text), &auth, NOW), Ok(()));
    }

    #[test]
    fn a_stale_epoch_refusal_is_typed_and_names_no_id_or_number() {
        let refusal = Refusal::StaleEpoch;
        assert!(!format!("{refusal:?}").contains("abab"));
        assert!(!format!("{refusal:?}").contains('3'));
    }

    #[test]
    fn an_unconfirmed_epoch_refusal_is_typed_and_names_no_id_or_number() {
        let refusal = Refusal::EpochUnconfirmed;
        assert!(!format!("{refusal:?}").contains("abab"));
        assert!(!format!("{refusal:?}").contains('3'));
    }

    // ---- C1-4: the ops/panel header door (RED first) ----

    fn principal_headers(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            PRINCIPAL_CREDENTIAL_HEADER,
            value.parse().expect("a valid header value"),
        );
        headers
    }

    fn principal_auth() -> ConsoleAuth {
        ConsoleAuth {
            c1_verify: true,
            ..auth()
        }
    }

    fn principal_door<'a>(
        target: &'a str,
        replay: &'a crate::principal::ReplayLog,
    ) -> crate::remote::PrincipalDoor<'a> {
        crate::remote::PrincipalDoor {
            target,
            pin: Some(crate::node::WorkspacePin::from_credential(
                &"07".repeat(16),
                1,
            )),
            replay,
            root_key: Some(SigningKey::from_bytes(&[0x44; 32]).verifying_key()),
            subkey_min_epoch: 0,
        }
    }

    /// The binding of the `/ops/frames` handshake the ops door serves.
    fn ops_request(path: &str) -> crate::principal::RequestBinding<'_> {
        crate::principal::RequestBinding::WsOpen(path)
    }

    /// The binding of one page API call.
    fn page_request<'a>(
        method: &'a str,
        path: &'a str,
        body: Option<&'a serde_json::Value>,
    ) -> crate::principal::RequestBinding<'a> {
        crate::principal::RequestBinding::PageApi { method, path, body }
    }

    fn principal_text(
        role: summrise_protocol::Role,
        target: &str,
        request: &crate::principal::RequestBinding<'_>,
    ) -> String {
        serde_json::to_string(&crate::remote::tests::signed_principal_bound_to(
            target, role, None, request,
        ))
        .expect("a credential value")
    }

    #[test]
    fn the_ops_door_accepts_one_assertion_header_and_refuses_two_or_an_oversized_one() {
        let target = format!("ops:{}", device_id());
        let replay = crate::principal::ReplayLog::new();
        let door = principal_door(&target, &replay);
        let request = ops_request("/ops/frames");
        let text = principal_text(summrise_protocol::Role::Admin, &target, &request);

        assert!(matches!(
            authorize_with_principal(
                &principal_headers(&text),
                &principal_auth(),
                NOW,
                Some(&door),
                &request,
            ),
            Ok(Admission::Principal(_))
        ));

        let mut repeated = principal_headers(&text);
        repeated.append(
            PRINCIPAL_CREDENTIAL_HEADER,
            text.parse().expect("a second header value"),
        );
        assert_eq!(
            authorize_with_principal(&repeated, &principal_auth(), NOW, Some(&door), &request),
            Err(Refusal::PrincipalDenied("malformed"))
        );

        let oversized = format!("{text}{}", " ".repeat(MAX_CREDENTIAL_HEADER_BYTES + 1));
        assert_eq!(
            authorize_with_principal(
                &principal_headers(&oversized),
                &principal_auth(),
                NOW,
                Some(&door),
                &request,
            ),
            Err(Refusal::PrincipalDenied("malformed"))
        );
    }

    #[test]
    fn a_member_is_refused_at_the_admin_door_and_a_grant_cannot_ride_along() {
        let target = format!("ops:{}", device_id());
        let replay = crate::principal::ReplayLog::new();
        let door = principal_door(&target, &replay);
        let request = ops_request("/ops/frames");
        let member = principal_text(summrise_protocol::Role::Member, &target, &request);
        // A fresh replay log isolates the role check from the proof already spent above.
        let member_replay = crate::principal::ReplayLog::new();
        let member_door = principal_door(&target, &member_replay);
        assert_eq!(
            authorize_with_principal(
                &principal_headers(&member),
                &principal_auth(),
                NOW,
                Some(&member_door),
                &request,
            ),
            Err(Refusal::PrincipalDenied("role_denied"))
        );

        let mut both = principal_headers(&member);
        both.insert(
            CONSOLE_GRANT_HEADER,
            valid().parse().expect("a grant value"),
        );
        assert_eq!(
            authorize_with_principal(&both, &principal_auth(), NOW, Some(&door), &request),
            Err(Refusal::PrincipalDenied("malformed"))
        );
    }

    #[test]
    fn with_verification_off_the_header_is_ignored_exactly_as_before() {
        let target = format!("ops:{}", device_id());
        let request = ops_request("/ops/frames");
        let text = principal_text(summrise_protocol::Role::Admin, &target, &request);
        assert_eq!(
            authorize_with_principal(&principal_headers(&text), &auth(), NOW, None, &request),
            Err(Refusal::NoGrant),
            "a build that predates C1 still needs its grant header"
        );
    }

    #[test]
    fn the_panel_door_dual_reads_assertion_then_the_panel_token() {
        let target = format!("panel:{}", device_id());
        let replay = crate::principal::ReplayLog::new();
        let door = principal_door(&target, &replay);
        let request = page_request("GET", "/api/activity", None);
        let admin = principal_text(summrise_protocol::Role::Admin, &target, &request);
        assert!(matches!(
            authorize_with_principal(
                &principal_headers(&admin),
                &principal_auth(),
                NOW,
                Some(&door),
                &request,
            ),
            Ok(Admission::Principal(_))
        ));
        let member = principal_text(summrise_protocol::Role::Member, &target, &request);
        let member_replay = crate::principal::ReplayLog::new();
        let member_door = principal_door(&target, &member_replay);
        assert_eq!(
            authorize_with_principal(
                &principal_headers(&member),
                &principal_auth(),
                NOW,
                Some(&member_door),
                &request,
            ),
            Err(Refusal::PrincipalDenied("role_denied"))
        );
    }

    #[test]
    fn an_ops_proof_for_one_path_is_refused_at_another() {
        let target = format!("ops:{}", device_id());
        let replay = crate::principal::ReplayLog::new();
        let door = principal_door(&target, &replay);
        let own = ops_request("/ops/frames");
        let text = principal_text(summrise_protocol::Role::Admin, &target, &own);

        assert_eq!(
            authorize_with_principal(
                &principal_headers(&text),
                &principal_auth(),
                NOW,
                Some(&door),
                &ops_request("/ops/other"),
            ),
            Err(Refusal::PrincipalDenied("request_mismatch")),
            "a proof for one handshake never authorizes another path"
        );
        assert!(
            matches!(
                authorize_with_principal(
                    &principal_headers(&text),
                    &principal_auth(),
                    NOW,
                    Some(&door),
                    &own,
                ),
                Ok(Admission::Principal(_))
            ),
            "a mismatch consumes no nonce: the proof is still good for its own request"
        );
        assert_eq!(
            authorize_with_principal(
                &principal_headers(&text),
                &principal_auth(),
                NOW,
                Some(&door),
                &own,
            ),
            Err(Refusal::PrincipalDenied("replay")),
            "and only once"
        );
    }

    #[test]
    fn a_page_proof_for_one_request_is_refused_at_another() {
        let target = format!("panel:{}", device_id());
        let replay = crate::principal::ReplayLog::new();
        let door = principal_door(&target, &replay);
        let body = serde_json::json!({ "name": "x" });
        let own = page_request("POST", "/api/activity", Some(&body));
        let text = principal_text(summrise_protocol::Role::Admin, &target, &own);

        assert_eq!(
            authorize_with_principal(
                &principal_headers(&text),
                &principal_auth(),
                NOW,
                Some(&door),
                // The same method and path, a different body: the body is part of the call.
                &page_request("POST", "/api/activity", None),
            ),
            Err(Refusal::PrincipalDenied("request_mismatch")),
            "a proof for one page call never authorizes another"
        );
        assert!(matches!(
            authorize_with_principal(
                &principal_headers(&text),
                &principal_auth(),
                NOW,
                Some(&door),
                &own,
            ),
            Ok(Admission::Principal(_))
        ));
    }

    // ---- C5b M1 Step 7: the certificate sibling at the panel/ops header door ----
    //
    // The certificate rides as a sibling member of the credential header document (the
    // browser entry's shape); the door chain-checks it through the same `admit_principal`
    // the mesh door runs. A malformed sibling is refused at the parse layer; a broken chain
    // is the door's closed `bad_signature`, never a root fallback.

    /// The root the panel-door fixture pins (`principal_door` above).
    fn panel_root() -> SigningKey {
        SigningKey::from_bytes(&[0x44; 32])
    }

    fn panel_certificate(issuer: &SigningKey, epoch: u64, issued_at_ms: u64) -> SubkeyCertificate {
        summrise_protocol::sign_subkey(issuer, epoch, &subkey_key().verifying_key(), issued_at_ms)
    }

    /// A subkey-signed credential header document, with `sibling` beside the credential.
    fn subkey_principal_text_with_sibling(
        role: summrise_protocol::Role,
        target: &str,
        request: &crate::principal::RequestBinding<'_>,
        sibling: Value,
    ) -> String {
        let credential = crate::remote::tests::signed_principal_signed_by(
            &subkey_key(),
            target,
            role,
            None,
            NOW,
            1,
            NOW + 60_000,
            request,
        );
        let mut value = credential.to_value();
        value
            .as_object_mut()
            .expect("a credential object")
            .insert("subkey".to_owned(), sibling);
        serde_json::to_string(&value).expect("a credential value")
    }

    #[test]
    fn a_chained_subkey_certificate_sibling_is_admitted_at_the_panel_door() {
        let target = format!("ops:{}", device_id());
        let replay = crate::principal::ReplayLog::new();
        let door = principal_door(&target, &replay);
        let request = ops_request("/ops/frames");
        let sibling = panel_certificate(&panel_root(), 1, NOW - 1_000).to_value();
        let text = subkey_principal_text_with_sibling(
            summrise_protocol::Role::Admin,
            &target,
            &request,
            sibling,
        );
        assert!(
            matches!(
                authorize_with_principal(
                    &principal_headers(&text),
                    &principal_auth(),
                    NOW,
                    Some(&door),
                    &request,
                ),
                Ok(Admission::Principal(_))
            ),
            "the sibling chains to the door's pinned root at the assertion's epoch"
        );
    }

    #[test]
    fn a_broken_certificate_sibling_is_the_closed_bad_signature() {
        let target = format!("ops:{}", device_id());
        let request = ops_request("/ops/frames");
        let cases: Vec<(&str, Value)> = vec![
            (
                "a certificate another root signed",
                panel_certificate(&SigningKey::from_bytes(&[0x53; 32]), 1, NOW - 1_000).to_value(),
            ),
            (
                "an expired certificate",
                panel_certificate(
                    &panel_root(),
                    1,
                    NOW - summrise_protocol::MAX_SUBKEY_CERT_AGE_MS - 1,
                )
                .to_value(),
            ),
            (
                "a certificate for another epoch than the assertion",
                panel_certificate(&panel_root(), 2, NOW - 1_000).to_value(),
            ),
        ];
        for (label, sibling) in cases {
            let replay = crate::principal::ReplayLog::new();
            let door = principal_door(&target, &replay);
            let text = subkey_principal_text_with_sibling(
                summrise_protocol::Role::Admin,
                &target,
                &request,
                sibling,
            );
            assert_eq!(
                authorize_with_principal(
                    &principal_headers(&text),
                    &principal_auth(),
                    NOW,
                    Some(&door),
                    &request,
                ),
                Err(Refusal::PrincipalDenied("bad_signature")),
                "{label}: refused by the door's one closed code, never the root"
            );
        }
    }

    #[test]
    fn a_malformed_certificate_sibling_is_refused_at_the_parse_layer() {
        let target = format!("ops:{}", device_id());
        let replay = crate::principal::ReplayLog::new();
        let door = principal_door(&target, &replay);
        let request = ops_request("/ops/frames");
        for sibling in [
            serde_json::json!("subkey"),
            serde_json::json!({ "epoch": 1 }),
        ] {
            let text = subkey_principal_text_with_sibling(
                summrise_protocol::Role::Admin,
                &target,
                &request,
                sibling.clone(),
            );
            assert_eq!(
                authorize_with_principal(
                    &principal_headers(&text),
                    &principal_auth(),
                    NOW,
                    Some(&door),
                    &request,
                ),
                Err(Refusal::PrincipalDenied("malformed")),
                "{sibling} is not a certificate shape"
            );
        }
    }

    #[test]
    fn a_root_signed_assertion_without_a_sibling_is_admitted_as_before() {
        let target = format!("panel:{}", device_id());
        let replay = crate::principal::ReplayLog::new();
        let door = principal_door(&target, &replay);
        let request = page_request("GET", "/api/activity", None);
        let text = principal_text(summrise_protocol::Role::Admin, &target, &request);
        assert!(
            matches!(
                authorize_with_principal(
                    &principal_headers(&text),
                    &principal_auth(),
                    NOW,
                    Some(&door),
                    &request,
                ),
                Ok(Admission::Principal(_))
            ),
            "no sibling is the root path, exactly as before this step"
        );
    }
}
