//! The C4 control fact on the wire: the signed epoch frame and its broadcast.
//!
//! A bump persists the workspace's new grant epoch; this module is how a connected device learns
//! it inside the 60 s gate instead of at its next reconnect. The frame is control-only - no call,
//! no waiter, no answer - and signed with the grant key the devices already pin.

use std::time::Duration;

use ed25519_dalek::Signer;
use summrise_protocol::{ControlStateV1, Frame as ProtocolFrame};

use crate::channels::PresenceRow;

use super::AppState;

/// The console's signed current-epoch fact for its one local workspace, as a control-only frame.
///
/// The workspace comes from the verified record, never the request; the signature is over the
/// wire's canonical message with the grant key the devices already pin.
pub(super) fn signed_control_frame(app: &AppState, workspace: &str, epoch: u64) -> Option<String> {
    let mut control = ControlStateV1::new(workspace, epoch, (app.now)(), &"00".repeat(64)).ok()?;
    let signature = app.grant_key.sign(control.canonical_message().as_bytes());
    control.signature = crate::hex::encode(&signature.to_bytes());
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
        subkey: None,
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
}
