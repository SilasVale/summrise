//! The Ops wire vocabulary: the gap a stream reports and the frame it sends, split out of
//! `ops.rs`.
//!
//! [`GapReason`] is the closed reason vocabulary, [`GapEvent`] is one explicit loss marker
//! and [`OpsFrame`] is the union of what the Ops stream sends. The replay ring that produces
//! them stays in the parent module.

use serde::Serialize;
use serde_json::Value;

/// The closed reason vocabulary of an Ops `gap` (backend §2). No other reason is emitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) enum GapReason {
    /// A bounded ring evicted an event, or a cursor fell behind the retained window.
    BroadcastLag,
    /// The cursor names another boot or host epoch: restart from newest, never reorder.
    JournalReset,
    /// The reported half was lost; no device fact is inferred from the silence.
    HeartbeatLost,
    /// The relay went down; the viewer has a last-known view, not a live one.
    RelayDown,
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl GapReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            GapReason::BroadcastLag => "broadcast_lag",
            GapReason::JournalReset => "journal_reset",
            GapReason::HeartbeatLost => "heartbeat_lost",
            GapReason::RelayDown => "relay_down",
        }
    }
}

/// One explicit gap frame. `count` is the number of rows actually evicted or known lost — never
/// a guess at how many events might have existed in the range.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) struct GapEvent {
    /// First missing sequence, inclusive.
    pub(crate) from: u64,
    /// Last missing sequence, inclusive.
    pub(crate) to: u64,
    /// Rows actually evicted/known lost in this range.
    pub(crate) count: usize,
    pub(crate) reason: GapReason,
    /// The clock domain the gap belongs to.
    pub(crate) source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) boot: Option<String>,
    /// The single-flight reread URL that can close the gap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reread: Option<String>,
    /// How many older gap markers were folded into this one (0 for a fresh eviction).
    #[serde(skip_serializing_if = "is_zero")]
    pub(crate) coalesced: usize,
    /// Reasons of folded markers that differ from `reason`. Range and count are still included;
    /// the earlier reason is retained here instead of being silently discarded.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) prior_reasons: Vec<GapReason>,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

/// One frame the Ops stream sends: a real row, or an explicit gap marker.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) enum OpsFrame {
    Event(Value),
    Gap(GapEvent),
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl OpsFrame {
    /// The wire frame shape from backend §2: `{event, cursor}` / `{gap:{...}}`. M0-T4 adds the
    /// cursor to event frames because only it owns subscriber cursors.
    pub(crate) fn into_value(self) -> Value {
        match self {
            OpsFrame::Event(row) => serde_json::json!({ "event": row }),
            OpsFrame::Gap(gap) => serde_json::json!({ "gap": gap }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gap_reasons_are_a_closed_vocabulary_with_count_and_reason() {
        for (reason, wire) in [
            (GapReason::BroadcastLag, "broadcast_lag"),
            (GapReason::JournalReset, "journal_reset"),
            (GapReason::HeartbeatLost, "heartbeat_lost"),
            (GapReason::RelayDown, "relay_down"),
        ] {
            assert_eq!(reason.as_str(), wire);
        }
        let gap = GapEvent {
            from: 3,
            to: 4,
            count: 2,
            reason: GapReason::BroadcastLag,
            source: "device_journal".to_owned(),
            boot: None,
            reread: None,
            coalesced: 0,
            prior_reasons: Vec::new(),
        };
        let value = serde_json::to_value(&gap).expect("the gap serialises");
        assert_eq!(value["reason"], serde_json::json!("broadcast_lag"));
        assert_eq!(value["count"], serde_json::json!(2));
        assert_eq!(value["from"], serde_json::json!(3));
        assert_eq!(value["to"], serde_json::json!(4));
        assert!(value.get("boot").is_none() && value.get("reread").is_none());
    }
}
