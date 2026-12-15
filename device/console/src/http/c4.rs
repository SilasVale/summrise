//! The C4 control fact on the wire: the signed epoch frame a joining channel is owed.
//!
//! C4 of C5b M3b removed the console's broadcast sites with the routes that bumped the epoch
//! (C3b): the control role owns every bump now, and the device's join is what still reads this
//! signer. The frame is control-only - no call, no waiter, no answer - and signed with the grant
//! key the devices already pin.

use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use summrise_protocol::{ControlStateV1, Frame as ProtocolFrame, SubkeyCertificate};

use super::AppState;

/// Sign one control fact, returning its hex signature and the certificate to carry beside it.
///
/// With no subkey configured this is the root path, unchanged: the grant key signs and no
/// certificate is carried. With one configured, the certificate must chain to the root at the
/// fact's own epoch (`verify_chain`, root signature first) and name the configured key before
/// that key signs; any failure is a refusal (`None`) - a broken subkey never silently falls
/// back to the root, which is the assertion mint's rule (`assertion.rs` `mint_with`).
fn sign_control_fact(
    control: &ControlStateV1,
    grant_key: &SigningKey,
    subkey: Option<&crate::assertion::Subkey>,
    now_ms: u64,
) -> Option<(String, Option<SubkeyCertificate>)> {
    let message = control.canonical_message();
    let (signing, certificate) = crate::assertion::subkey_signing_key(
        grant_key,
        subkey.map(crate::assertion::Subkey::mint),
        control.grant_epoch,
        now_ms,
    )
    .ok()?;
    Some((
        crate::hex::encode(&signing.sign(message.as_bytes()).to_bytes()),
        certificate,
    ))
}

/// The console's signed current-epoch fact for its one local workspace, as a control-only frame.
///
/// The workspace comes from the verified record, never the request; the signature is over the
/// wire's canonical message with the grant key the devices already pin - or, when an epoch
/// subkey is configured, with that subkey after its certificate chains to the root at this
/// epoch, the certificate riding beside the fact in the frame's `subkey` member. A fact that
/// cannot be lawfully signed is not sent (`None`); the next bump or retry states it again.
pub(super) fn signed_control_frame(app: &AppState, workspace: &str, epoch: u64) -> Option<String> {
    let now_ms = (app.now)();
    let mut control = ControlStateV1::new(workspace, epoch, now_ms, &"00".repeat(64)).ok()?;
    let (signature, certificate) =
        sign_control_fact(&control, &app.grant_key, app.subkey.as_ref(), now_ms)?;
    control.signature = signature;
    serde_json::to_string(&ProtocolFrame {
        id: 0,
        mcp: None,
        subscribe: None,
        events: None,
        unsubscribe: None,
        grant: None,
        token: None,
        principal: None,
        trace: None,
        control: Some(control),
        entry: None,
        revocations: None,
        entry_stream: None,
        entry_stream_up: None,
        subkey: certificate,
    })
    .ok()
}

/// Start this process's one control-retry task, if it is not running.
///
/// The task is the delivery obligation's clock: it ticks once a second and
/// [`ChannelRegistry::retry_pending_control`] decides per device whether ten seconds have passed.
/// One task per process is enough because the ledger lives in the one registry; the first device
/// join starts it and it lives as long as the process.
pub(super) fn start_control_retry(app: &AppState) {
    static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut last_stuck = 0;
        let mut last_revocation_stuck = 0;
        loop {
            tick.tick().await;
            let now = (app.now)();
            app.channels.retry_pending_control(now);
            app.channels.retry_pending_revocations(now);
            // Until the observability slice serves these on /health, the console's own log is
            // where a stuck fact is visible: one line when the count changes, not one a second.
            let stuck = app.channels.control_stuck(now);
            if stuck != last_stuck {
                eprintln!(
                    "summrise-console: control delivery: {} pending, {stuck} stuck past the gate",
                    app.channels.control_pending()
                );
                last_stuck = stuck;
            }
            let revocation_stuck = app.channels.revocation_stuck(now);
            if revocation_stuck != last_revocation_stuck {
                eprintln!(
                    "summrise-console: revocation delivery: {} pending, {revocation_stuck} stuck past the gate",
                    app.channels.revocation_pending()
                );
                last_revocation_stuck = revocation_stuck;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::SigningKey;

    use super::*;

    const NOW: u64 = 1_700_000_000_000;

    fn root_key() -> SigningKey {
        SigningKey::from_bytes(&[0x51; 32])
    }

    fn sub_key() -> SigningKey {
        SigningKey::from_bytes(&[0x52; 32])
    }

    fn fact(epoch: u64) -> ControlStateV1 {
        ControlStateV1::new(&"ab".repeat(16), epoch, NOW, &"00".repeat(64))
            .expect("a valid control fact")
    }

    fn configured(
        certificate_epoch: u64,
        certificate_root: &SigningKey,
        issued_at_ms: u64,
    ) -> crate::assertion::Subkey {
        crate::assertion::Subkey {
            key: sub_key(),
            certificate: summrise_protocol::sign_subkey(
                certificate_root,
                certificate_epoch,
                &sub_key().verifying_key(),
                issued_at_ms,
            ),
            min_epoch: 0,
        }
    }

    #[test]
    fn a_root_only_control_fact_signs_with_the_root_and_carries_no_certificate() {
        let root = root_key();
        let (signature, certificate) =
            sign_control_fact(&fact(3), &root, None, NOW).expect("the root path signs");
        assert_eq!(
            certificate, None,
            "no subkey configured means no certificate"
        );
        assert_eq!(
            signature,
            crate::hex::encode(&root.sign(fact(3).canonical_message().as_bytes()).to_bytes()),
            "the root-only fact is signed exactly as before"
        );
    }

    #[test]
    fn a_subkey_control_fact_signs_with_the_subkey_and_carries_its_certificate() {
        let root = root_key();
        let subkey = configured(3, &root, NOW);
        let (signature, certificate) = sign_control_fact(&fact(3), &root, Some(&subkey), NOW)
            .expect("the chained subkey signs");
        assert_eq!(certificate, Some(subkey.certificate.clone()));
        assert_eq!(
            signature,
            crate::hex::encode(
                &sub_key()
                    .sign(fact(3).canonical_message().as_bytes())
                    .to_bytes()
            ),
            "the fact is signed by the epoch subkey, not the root"
        );
    }

    #[test]
    fn a_broken_subkey_certificate_refuses_the_control_fact_instead_of_the_root() {
        let root = root_key();
        let other_root = SigningKey::from_bytes(&[0x53; 32]);
        let cases = [
            (
                "another root signed the certificate",
                configured(3, &other_root, NOW),
            ),
            (
                "the certificate names another epoch",
                configured(2, &root, NOW),
            ),
            (
                "the certificate is expired",
                configured(
                    3,
                    &root,
                    NOW.saturating_sub(summrise_protocol::MAX_SUBKEY_CERT_AGE_MS + 1),
                ),
            ),
        ];
        for (label, subkey) in cases {
            assert!(
                sign_control_fact(&fact(3), &root, Some(&subkey), NOW).is_none(),
                "{label}: refused, never a silent root fallback"
            );
        }
        // A certificate chaining to a different key than the configured signer is refused too.
        let mut mismatched = configured(3, &root, NOW);
        mismatched.key = SigningKey::from_bytes(&[0x54; 32]);
        assert!(
            sign_control_fact(&fact(3), &root, Some(&mismatched), NOW).is_none(),
            "the configured key is not the one the certificate names"
        );
    }
}
