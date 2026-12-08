//! The console's grant, as the device's `/ops/frames` handshake reads it.
//!
//! The frame channel is the one device route a console may open with something narrower than this
//! boot's panel token: a short-lived, single-use, frames-only grant that the console signs with the
//! same key the device already pins for every remote MCP frame. The device verifies it offline:
//! the signature against the pinned console key, the device the grant names, its expiry with the
//! clock-skew allowance, the tool the route serves, and the nonce that makes one consent one use.
//!
//! This is deliberately the same order and the same rules as [`crate::remote::admit`], so a
//! reviewer has one decision to hold rather than two that can drift. Two differences are the
//! route's, not the grant's: a build with no pinned key refuses here instead of trusting the
//! transport (the panel token is the alternative, and `/ops/frames` is loopback-only anyway), and
//! the only tool this route can use is `browser.cast`.

use axum::http::HeaderMap;
use ed25519_dalek::VerifyingKey;
use summrise_core::grant::{self, GrantEnvelope, CLOCK_SKEW_MS};

use crate::remote::NonceLog;

/// The header the console's grant travels in, on the `/ops/frames` upgrade request.
pub(crate) use summrise_core::grant::CONSOLE_GRANT_HEADER;

/// The largest grant header the device reads. The console's envelope is a few hundred bytes; the
/// bound keeps an unauthenticated caller from making the device parse an arbitrarily large string.
pub(crate) const MAX_GRANT_HEADER_BYTES: usize = 4096;

/// The one tool `/ops/frames` needs: the registry name the console signs into the grant.
pub(crate) const OPS_FRAMES_TOOL: &str = "browser.cast";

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
}

/// Verify the grant on one `/ops/frames` request, or say why not.
///
/// The order is [`crate::remote::admit`]'s: the signature first, because nothing in the grant is
/// believed before the bytes are the console's; then the device it names; then its expiry; then the
/// tool; and last the nonce, which is only meaningful once the grant is authentic and live.
pub(crate) fn authorize(
    headers: &HeaderMap,
    auth: &ConsoleAuth,
    now_ms: u64,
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
    let envelope: GrantEnvelope = serde_json::from_str(text).map_err(|_| Refusal::Malformed)?;

    // Fail closed: unlike the MCP channel, this route has an alternative credential (the panel
    // token), so an unpinned build must not fall back to trusting the transport.
    let Some(key) = auth.key.as_ref() else {
        return Err(Refusal::NoKey);
    };
    let Some(device_id) = auth.device_id.as_deref() else {
        return Err(Refusal::DeviceMismatch);
    };

    grant::verify(&envelope.grant, &envelope.signature, key).map_err(|_| Refusal::BadSignature)?;
    crate::node::admit_epoch(
        envelope.grant.grant_epoch,
        crate::node::current_pin().as_ref(),
    )
    .map_err(|_| Refusal::StaleEpoch)?;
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
}
