//! The C4 control fact on the wire: the signed epoch frame and its broadcast.
//!
//! A bump persists the workspace's new grant epoch; this module is how a connected device learns
//! it inside the 60 s gate instead of at its next reconnect. The frame is control-only - no call,
//! no waiter, no answer - and signed with the grant key the devices already pin.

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
pub(super) struct DeviceEpochView {
    pub(super) epoch: Option<u64>,
    pub(super) epoch_confirmed_at_ms: Option<u64>,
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
