//! The ops stream's wire pieces: the resume cursor, the gap fact and the two frame kinds.
//!
//! A cursor is always scoped to one device before it is handed back, so a snapshot cannot send a
//! viewer into another machine's stream; a gap is a fact about missing rows, never an invented row.

use serde::Serialize;
use serde_json::{json, Value};

/// `(source, epoch, boot, device, seq)` resume cursor, wire-compatible with the reviewed M0-T3
/// `LastEventId` (substrate commit `2bcbaa9e`). The device is part of the stream identity: a cursor
/// from one machine must never silently resume another machine's rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub(crate) source: String,
    pub(crate) epoch: Option<String>,
    pub(crate) boot: Option<String>,
    pub(crate) device: Option<String>,
    pub(crate) seq: u64,
}

impl Cursor {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let parts: Vec<&str> = raw.trim().split(':').collect();
        let dash = |part: &str| {
            if part == "-" || part.is_empty() {
                None
            } else {
                Some(part.to_owned())
            }
        };
        match parts.as_slice() {
            ["ops", source, epoch, boot, device, seq] => Some(Self {
                source: (*source).to_owned(),
                epoch: dash(epoch),
                boot: dash(boot),
                device: dash(device),
                seq: seq.parse().ok()?,
            }),
            // The legacy `device:<device>:<seq>` cursor names the device's journal namespace.
            ["device", device, seq] => Some(Self {
                source: "device_journal".to_owned(),
                epoch: None,
                boot: None,
                device: Some((*device).to_owned()),
                seq: seq.parse().ok()?,
            }),
            _ => None,
        }
    }

    pub(crate) fn from_row(row: &Value) -> Option<Self> {
        let seq = row
            .get("seq")
            .or_else(|| row.get("machine_seq"))
            .and_then(Value::as_u64)?;
        Some(Self {
            source: row
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            epoch: row.get("epoch").and_then(Value::as_str).map(str::to_owned),
            boot: row.get("boot").and_then(Value::as_str).map(str::to_owned),
            device: row
                .get("device")
                .or_else(|| row.get("device_id"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            seq,
        })
    }

    pub(crate) fn to_header(&self) -> String {
        format!(
            "ops:{}:{}:{}:{}:{}",
            self.source,
            self.epoch.as_deref().unwrap_or("-"),
            self.boot.as_deref().unwrap_or("-"),
            self.device.as_deref().unwrap_or("-"),
            self.seq
        )
    }

    pub(crate) fn same_stream(&self, other: &Cursor) -> bool {
        self.source == other.source
            && self.epoch == other.epoch
            && self.boot == other.boot
            && self.device == other.device
    }
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// A gap is a fact about missing rows, never an invented row. `count` is the width of the missing
/// seq range; `coalesced` says how many older gaps this one stands for, and `prior_reasons` keeps
/// the reasons those older gaps carried instead of silently dropping them (review fix F4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct GapEvent {
    pub(crate) from: u64,
    pub(crate) to: u64,
    pub(crate) count: usize,
    pub(crate) reason: &'static str,
    pub(crate) source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) boot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reread: Option<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) coalesced: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) prior_reasons: Vec<String>,
}

impl GapEvent {
    /// A reread URL keeps the device in both the cursor and the query, so a client that follows it
    /// cannot resume another machine's stream (review fix F2).
    pub(crate) fn reread_for(source: &str, device: Option<&str>, seq: u64) -> String {
        let device = device.unwrap_or("-");
        let url = format!(
            "/ops/query?after=ops:{}:-:-:{}:{}",
            source,
            device,
            seq.saturating_sub(1)
        );
        if device == "-" {
            url
        } else {
            format!("{url}&device={device}")
        }
    }

    pub(crate) fn broadcast_lag(source: &str, device: Option<&str>, from: u64, to: u64) -> Self {
        Self {
            from,
            to,
            count: (to.saturating_sub(from) + 1) as usize,
            reason: "broadcast_lag",
            source: source.to_owned(),
            boot: None,
            reread: Some(Self::reread_for(source, device, from)),
            coalesced: 0,
            prior_reasons: Vec::new(),
        }
    }
}

/// The two frame kinds on the ops event channel. `into_value` is the wire envelope; the handler
/// adds the cursor to event frames (backend §2).
pub(crate) enum OpsFrame {
    Event(Value),
    Gap(GapEvent),
}

impl OpsFrame {
    pub(crate) fn into_value(self) -> Value {
        match self {
            OpsFrame::Event(row) => json!({ "event": row }),
            OpsFrame::Gap(gap) => json!({ "gap": gap }),
        }
    }
}
