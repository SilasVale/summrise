//! The C4 control fact on the wire: the signed epoch frame and its broadcast.
//!
//! A bump persists the workspace's new grant epoch; this module is how a connected device learns
//! it inside the 60 s gate instead of at its next reconnect. The frame is control-only - no call,
//! no waiter, no answer - and signed with the grant key the devices already pin.

use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use summrise_protocol::{ControlStateV1, Frame as ProtocolFrame, SubkeyCertificate};

use crate::channels::PresenceRow;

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
    match subkey {
        None => Some((
            crate::hex::encode(&grant_key.sign(message.as_bytes()).to_bytes()),
            None,
        )),
        Some(subkey) => {
            let chained = subkey
                .certificate
                .verify_chain(
                    &grant_key.verifying_key(),
                    subkey.min_epoch,
                    control.grant_epoch,
                    now_ms,
                )
                .ok()?;
            if chained != subkey.key.verifying_key() {
                return None;
            }
            Some((
                crate::hex::encode(&subkey.key.sign(message.as_bytes()).to_bytes()),
                Some(subkey.certificate.clone()),
            ))
        }
    }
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

/// Tell every connected device about the workspace's new epoch.
///
/// Every bump site calls this right after it persists the bump: the bump is the revocation and the
/// broadcast is how a connected device learns it inside the 60 s gate instead of at a reconnect.
pub(super) fn broadcast_epoch(app: &AppState, workspace_id: &str, epoch: u64) {
    if let Some(frame) = signed_control_frame(app, workspace_id, epoch) {
        app.channels
            .broadcast_epoch(&app.workspace_id(), epoch, frame);
    }
}

/// The C4 members one device row carries: the epoch the ledger says was applied, the moment
/// the presence row confirmed it, and whether a fact is still owed.
///
/// Flattened into the fleet row, so the wire keeps these as its own top-level members.
#[derive(serde::Serialize)]
pub(super) struct DeviceEpochView {
    /// The epoch the device reported applying, once it reports one. Omitted when it never said: a
    /// device that sent nothing has no epoch, and zero would be an invented one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) epoch: Option<u64>,
    /// When that epoch was confirmed, when the console knows it. Omitted for the same reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) epoch_confirmed_at_ms: Option<u64>,
    /// Whether the console still owes this device an epoch fact: it advertised control state and
    /// has not reported applying the workspace's current epoch. `/health` carries the aggregate
    /// counts; this is the per-device answer, and it is always a boolean, never a name.
    pub(super) control_pending: bool,
}

impl DeviceEpochView {
    /// Read one device's C4 state for a fleet row.
    ///
    /// `workspace_epoch` is the caller's one snapshot of the workspace; reading it per device
    /// could mix two epochs inside one answer.
    ///
    /// The applied epoch is the delivery ledger's, not the presence row's: the row's copy is
    /// rebuilt on reconnect while the ledger remembers the last ack. The confirmation moment is
    /// the presence row's, and stays absent until something records one. A fact is owed until
    /// the device reports applying the epoch or a newer one: the ledger clears it on
    /// `pending.epoch <= reported`, so a reported epoch above the workspace's owes nothing.
    pub(super) fn read(
        app: &AppState,
        device_id: &str,
        row: Option<&PresenceRow>,
        workspace_epoch: u64,
    ) -> Self {
        let epoch = app.channels.applied_epoch(device_id);
        let epoch_confirmed_at_ms = row.and_then(|row| row.epoch_confirmed_at_ms);
        let control_pending = app.channels.supports_control(device_id)
            && epoch.is_none_or(|applied| applied < workspace_epoch);
        Self {
            epoch,
            epoch_confirmed_at_ms,
            control_pending,
        }
    }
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

    /// The C4 members are the row's own top-level keys once flattened: present when known, and
    /// absent - not null, not zero - when the console never saw them.
    #[test]
    fn the_device_epoch_view_keeps_the_wire_shape() {
        let confirmed = DeviceEpochView {
            epoch: Some(7),
            epoch_confirmed_at_ms: Some(2),
            control_pending: true,
        };
        assert_eq!(
            serde_json::to_value(confirmed).expect("the view serializes"),
            serde_json::json!({
                "epoch": 7,
                "epoch_confirmed_at_ms": 2,
                "control_pending": true,
            })
        );

        let unknown = DeviceEpochView {
            epoch: None,
            epoch_confirmed_at_ms: None,
            control_pending: false,
        };
        assert_eq!(
            serde_json::to_value(unknown).expect("the view serializes"),
            serde_json::json!({ "control_pending": false }),
            "never said is an absence, never an invented epoch or moment"
        );
    }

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
