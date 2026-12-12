//! The device's unsolicited reports: status-frame fields and pushed journal events.
//!
//! A frame without an envelope id is the device telling the console something it did not ask
//! for. [`Unsolicited::from_value`] is the one place that decides which of those it is and reads
//! its sections; the answer path is [`super::frame`]'s.

use serde_json::Value;

use summrise_protocol::{ServiceName, ServiceRegistration};

use crate::audit::parse_channel_gap_ms;

/// The two sections an unsolicited status frame may carry: the machine facts and the device's own
/// update story. Either may be absent; a frame with neither is simply not stored.
pub(in crate::channels) struct Unsolicited {
    /// Whether this is the device's host status report (as opposed to a pushed journal event).
    pub(in crate::channels) status: bool,
    pub(in crate::channels) host: Option<serde_json::Value>,
    pub(in crate::channels) update: Option<serde_json::Value>,
    /// The device's measured channel gap on the first frame after a loss, when it sent one.
    pub(in crate::channels) gap_ms: Option<u64>,
    /// A pushed event from the device's own journal, relayed to the page's stream.
    pub(in crate::channels) events: Option<serde_json::Value>,
    /// The range retention took from a subscription, which is not an event: it carries no journal
    /// sequence and is published as its own notice.
    pub(in crate::channels) reset: Option<serde_json::Value>,
    /// The services the device registered in this frame, already validated and version-checked.
    pub(in crate::channels) services: Option<Vec<ServiceName>>,
    /// The control-state version a device advertised in its status frame.
    pub(in crate::channels) control_state: Option<u32>,
    /// The epoch pin the device reported applying, when it reported one.
    pub(in crate::channels) epoch: Option<u64>,
    /// The revocation version a device advertised in its status frame.
    pub(in crate::channels) revocation_state: Option<u32>,
    /// The revocation epoch the device reported applying, when it reported one.
    pub(in crate::channels) revocation_epoch: Option<u64>,
}

impl Unsolicited {
    /// Read an unsolicited report, or `None` when `value` is an answer (it carries an id).
    pub(super) fn from_value(value: &Value) -> Option<Self> {
        if let Some(event) = value.get("evt") {
            if let Some(reset) = event.get("reset") {
                return Some(Self {
                    status: false,
                    host: None,
                    update: None,
                    gap_ms: None,
                    events: None,
                    reset: Some(reset.clone()),
                    services: None,
                    control_state: None,
                    epoch: None,
                    revocation_state: None,
                    revocation_epoch: None,
                });
            }
            return Some(Self {
                status: false,
                host: None,
                update: None,
                gap_ms: None,
                events: Some(event.clone()),
                reset: None,
                services: None,
                control_state: None,
                epoch: None,
                revocation_state: None,
                revocation_epoch: None,
            });
        }
        if value.get("id").is_some() {
            return None;
        }
        Some(Self {
            status: true,
            host: value.get("host").cloned(),
            update: value.get("update").cloned(),
            gap_ms: parse_channel_gap_ms(value.get("channel_gap_ms")),
            events: None,
            reset: None,
            services: value.get("services").and_then(parse_services),
            control_state: value
                .get("features")
                .and_then(|features| features.get("control_state"))
                .and_then(Value::as_u64)
                .and_then(|version| u32::try_from(version).ok()),
            epoch: value.get("epoch").and_then(Value::as_u64),
            revocation_state: value
                .get("features")
                .and_then(|features| features.get("revocations"))
                .and_then(Value::as_u64)
                .and_then(|version| u32::try_from(version).ok()),
            revocation_epoch: value.get("revocation_epoch").and_then(Value::as_u64),
        })
    }
}

/// The services a status frame registers, or `None` when it carries none this console can read.
///
/// A registration is read whole or not at all: a malformed name, a list over the wire bound or a
/// version this build does not know is logged and refused, never half-registered. An older device
/// that sends no section is the ordinary `None`, not a failure.
fn parse_services(raw: &Value) -> Option<Vec<ServiceName>> {
    let registration: ServiceRegistration = match serde_json::from_value(raw.clone()) {
        Ok(registration) => registration,
        Err(error) => {
            eprintln!("summrise-console: device sent a malformed service registration: {error}");
            return None;
        }
    };
    if !registration.understood() {
        eprintln!(
            "summrise-console: device sent service registration version {}; this console reads {}",
            registration.v,
            summrise_protocol::SERVICE_REGISTRATION_VERSION
        );
        return None;
    }
    Some(registration.names)
}
