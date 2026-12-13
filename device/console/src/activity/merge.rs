//! The Ops merge substrate: device record/journal rows and console activity rows joined on
//! `trace.call` per call (or on `boot.seq`, heartbeat step, frame id where there is no call),
//! deduplicated at ingestion, and ordered by `(source_rank, seq)` with `at_ms` only as a tie
//! inside one source.
//!
//! Moved verbatim out of `activity.rs`, which keeps the sentence wording; every public item is
//! re-exported from the parent so `crate::activity::merge_rows` and friends keep their paths.

use std::cmp::Ordering;
use std::collections::HashMap;

use serde::Serialize;
use serde_json::Value;

/// The only legal provenance labels (master §4.1 `lifecycle`).
///
/// `recorded` is a device-executed fact, `reported` is host intent (liveness only), and `relayed`
/// is the console's joined copy of a recorded call. There is no fourth value: the retired UI word
/// `executed` is not accepted here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) enum Provenance {
    Recorded,
    Reported,
    Relayed,
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl Provenance {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Provenance::Recorded => "recorded",
            Provenance::Reported => "reported",
            Provenance::Relayed => "relayed",
        }
    }

    /// Parse one wire label; anything outside the three legal values is rejected, never coerced.
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "recorded" => Some(Provenance::Recorded),
            "reported" => Some(Provenance::Reported),
            "relayed" => Some(Provenance::Relayed),
            _ => None,
        }
    }

    /// The provenance a row claims for itself, when it claims one.
    ///
    /// Both spellings are read because the master calls the field `lifecycle` while the taskbook
    /// calls the value "provenance"; an illegal value is a rejection, not a default.
    pub(crate) fn from_row(row: &Value) -> Option<Self> {
        row.get("lifecycle")
            .or_else(|| row.get("provenance"))
            .and_then(Value::as_str)
            .and_then(Self::parse)
    }

    fn rank(self) -> u8 {
        match self {
            Provenance::Recorded => 3,
            Provenance::Relayed => 2,
            Provenance::Reported => 1,
        }
    }
}

/// Where a row was observed. This is a clock domain and an ordering rank, not a trust claim:
/// trust is [`Provenance`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) enum RowSource {
    DeviceJournal,
    DeviceAudit,
    ConsoleAudit,
    ConsoleRelay,
    AgentHeartbeat,
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl RowSource {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            RowSource::DeviceJournal => "device_journal",
            RowSource::DeviceAudit => "device_audit",
            RowSource::ConsoleAudit => "console_audit",
            RowSource::ConsoleRelay => "console_relay",
            RowSource::AgentHeartbeat => "agent_heartbeat",
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "device_journal" => Some(RowSource::DeviceJournal),
            "device_audit" => Some(RowSource::DeviceAudit),
            "console_audit" => Some(RowSource::ConsoleAudit),
            "console_relay" => Some(RowSource::ConsoleRelay),
            "agent_heartbeat" => Some(RowSource::AgentHeartbeat),
            _ => None,
        }
    }

    /// Master §4.3: cross-source order is source-relative. The rank is fixed and does **not**
    /// compare raw `at_ms` from different clocks.
    pub(crate) fn rank(self) -> u8 {
        match self {
            RowSource::DeviceJournal => 0,
            RowSource::DeviceAudit => 1,
            RowSource::ConsoleAudit => 2,
            RowSource::ConsoleRelay => 3,
            RowSource::AgentHeartbeat => 4,
        }
    }
}

/// The dedup key of one ingested row (master §4.3).
///
/// `Id` is the canonical stable key of master §4.1: a begin and its late end share it, so the pair
/// collapses in place even when no `trace.call` was minted. `Call` is the join key of exactly one
/// proxied call — never a run or txn container; one txn holds many calls with different keys.
/// Other rows use `<source>:<boot>:<seq>` (master §4.3), heartbeat steps, or frame ids.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) enum DedupKey {
    Id(String),
    Call(String),
    BootSeq {
        source: &'static str,
        boot: String,
        seq: u64,
    },
    SourceSeq {
        source: &'static str,
        seq: u64,
    },
    HeartbeatStep {
        host: String,
        session: String,
        step: u64,
    },
    FrameId(String),
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl DedupKey {
    /// The key a real row carries, or `None` when joining it would require guessing.
    pub(crate) fn of(row: &Value, source: RowSource) -> Option<Self> {
        if let Some(id) = row
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            return Some(DedupKey::Id(id.to_owned()));
        }
        let call = row
            .get("trace")
            .and_then(|trace| match trace {
                Value::Object(_) => trace.get("call").and_then(Value::as_str),
                Value::String(raw) => Some(raw.as_str()),
                _ => None,
            })
            .or_else(|| row.get("trace_call").and_then(Value::as_str))
            .or_else(|| row.get("call").and_then(Value::as_str))
            .or_else(|| {
                row.get("event")
                    .and_then(|e| e.get("call"))
                    .and_then(Value::as_str)
            })
            .filter(|raw| !raw.is_empty());
        if let Some(call) = call {
            return Some(DedupKey::Call(call.to_owned()));
        }

        let frame = row
            .get("frame")
            .and_then(|frame| frame.get("frame_id"))
            .and_then(Value::as_str)
            .or_else(|| row.get("frame_id").and_then(Value::as_str))
            .filter(|raw| !raw.is_empty());
        if let Some(frame) = frame {
            return Some(DedupKey::FrameId(frame.to_owned()));
        }

        let seq = row
            .get("seq")
            .and_then(Value::as_u64)
            .or_else(|| {
                row.get("event")
                    .and_then(|e| e.get("seq"))
                    .and_then(Value::as_u64)
            })
            .or_else(|| row.get("machine_seq").and_then(Value::as_u64));
        let boot = row
            .get("boot")
            .and_then(|boot| match boot {
                Value::String(raw) => Some(raw.clone()),
                Value::Number(number) => Some(number.to_string()),
                _ => None,
            })
            .or_else(|| {
                row.get("boot_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .or_else(|| row.get("epoch").and_then(Value::as_str).map(str::to_owned));

        if source == RowSource::AgentHeartbeat {
            let host = row.get("host").and_then(Value::as_str);
            let session = row.get("session").and_then(Value::as_str);
            let step = row.get("step").and_then(Value::as_u64);
            if let (Some(host), Some(session), Some(step)) = (host, session, step) {
                return Some(DedupKey::HeartbeatStep {
                    host: host.to_owned(),
                    session: session.to_owned(),
                    step,
                });
            }
        }

        match (boot, seq) {
            (Some(boot), Some(seq)) => Some(DedupKey::BootSeq {
                source: source.as_str(),
                boot,
                seq,
            }),
            (None, Some(seq)) => Some(DedupKey::SourceSeq {
                source: source.as_str(),
                seq,
            }),
            // A boot with no sequence is not a `boot.seq` key: guessing one would invent order.
            (Some(_), None) | (None, None) => None,
        }
    }
}

/// One input to the merge: a real row plus where and how it was proved.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) struct MergeRow {
    pub(crate) source: RowSource,
    pub(crate) provenance: Provenance,
    pub(crate) row: Value,
}

/// What a merge produced. Every row in `rows` came from an input row; nothing is synthesised.
#[derive(Clone, Debug, Default, PartialEq)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) struct MergeOutcome {
    pub(crate) rows: Vec<Value>,
    /// Later rows that joined an existing key instead of adding a row.
    pub(crate) duplicates: usize,
    /// Rows with an illegal provenance claim or no safe dedup key.
    pub(crate) rejected: usize,
    /// Ends that arrived with no begin: kept out rather than invented as outcome rows.
    pub(crate) unmatched_ends: usize,
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
fn seq_of(row: &Value) -> u64 {
    row.get("seq")
        .and_then(Value::as_u64)
        .or_else(|| {
            row.get("event")
                .and_then(|e| e.get("seq"))
                .and_then(Value::as_u64)
        })
        .or_else(|| row.get("machine_seq").and_then(Value::as_u64))
        .unwrap_or(0)
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
fn at_of(row: &Value) -> u64 {
    row.get("at_ms")
        .and_then(Value::as_u64)
        .or_else(|| row.get("ts_ms").and_then(Value::as_u64))
        .unwrap_or(0)
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
fn is_outcome(row: &Value) -> bool {
    row.get("type")
        .or_else(|| row.get("kind"))
        .and_then(Value::as_str)
        .is_some_and(|kind| matches!(kind, "call.finished" | "call.denied" | "ToolEnd" | "TxnEnd"))
}

/// Copy fields the other half proved, without replacing this row's identity or clock.
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
fn join_fields(target: &mut Value, other: &Value) {
    let (Some(dst), Some(src)) = (target.as_object_mut(), other.as_object()) else {
        return;
    };
    for (key, value) in src {
        if matches!(
            key.as_str(),
            "lifecycle" | "source" | "seq" | "ts" | "at_ms" | "ts_ms" | "type" | "kind"
        ) {
            continue;
        }
        dst.entry(key.clone()).or_insert_with(|| value.clone());
    }
}

/// Union two payload objects without replacing either's facts: both halves are real input rows.
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
fn join_payload(target: &mut Value, other: &Value) {
    if let (Some(dst), Some(src)) = (
        target.get_mut("payload").and_then(Value::as_object_mut),
        other.get("payload").and_then(Value::as_object),
    ) {
        for (key, value) in src {
            dst.entry(key.clone()).or_insert_with(|| value.clone());
        }
    } else if let Some(payload) = other.get("payload") {
        target["payload"] = payload.clone();
    }
}

/// A late `end` updates the begin row in place: the outcome fields it actually carries land on
/// the existing row, and no second row is created.
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
fn join_outcome(target: &mut Value, end: &Value) {
    for key in [
        "status",
        "ok",
        "error_kind",
        "outcome_summary",
        "duration_ms",
        "machine_seq",
    ] {
        if let Some(value) = end.get(key) {
            target[key] = value.clone();
        }
    }
    if let Some(payload) = end.get("payload") {
        if let Some(dst) = target.get_mut("payload").and_then(Value::as_object_mut) {
            if let Some(src) = payload.as_object() {
                for (key, value) in src {
                    dst.insert(key.clone(), value.clone());
                }
            }
        } else {
            target["payload"] = payload.clone();
        }
    }
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
fn stamp(row: &mut Value, source: RowSource, provenance: Provenance) {
    row["source"] = Value::from(source.as_str());
    row["lifecycle"] = Value::from(provenance.as_str());
}

/// Merge device and console rows into one honest set (master §4.3).
///
/// Ingestion order is preserved. A keyed row that arrives twice enriches the row already emitted;
/// a `recorded` row outranks a `relayed` or `reported` copy for truth, and among equal provenance
/// the later sequence (then its clock) updates in place. A row that claims an illegal `lifecycle`
/// is rejected, as is one with no dedup key. An outcome half with no begin is counted and dropped,
/// because an unfinished half earns no outcome row.
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) fn merge_rows(rows: &[MergeRow]) -> MergeOutcome {
    struct Slot {
        row: Value,
        provenance: Provenance,
        seq: u64,
    }

    let mut outcome = MergeOutcome::default();
    let mut slots: Vec<Slot> = Vec::new();
    let mut by_key: HashMap<DedupKey, usize> = HashMap::new();
    for row in rows {
        if row
            .row
            .get("lifecycle")
            .or_else(|| row.row.get("provenance"))
            .is_some()
            && Provenance::from_row(&row.row) != Some(row.provenance)
        {
            outcome.rejected += 1;
            continue;
        }
        let Some(key) = DedupKey::of(&row.row, row.source) else {
            outcome.rejected += 1;
            continue;
        };
        let outcome_half = is_outcome(&row.row);
        if let Some(&index) = by_key.get(&key) {
            outcome.duplicates += 1;
            let slot = &mut slots[index];
            let stronger = row
                .provenance
                .rank()
                .cmp(&slot.provenance.rank())
                .then_with(|| seq_of(&row.row).cmp(&slot.seq))
                .then_with(|| at_of(&row.row).cmp(&at_of(&slot.row)))
                == Ordering::Greater;
            if stronger {
                let previous = slot.row.clone();
                let mut winner = row.row.clone();
                join_fields(&mut winner, &previous);
                // The display row keeps the begin's identity and clock; only the outcome half's
                // actual fields are adopted, so a late end never becomes a second row.
                for key in ["type", "kind", "seq", "ts", "at_ms", "ts_ms"] {
                    if let Some(value) = previous.get(key) {
                        winner[key] = value.clone();
                    }
                }
                join_payload(&mut winner, &previous);
                stamp(&mut winner, row.source, row.provenance);
                slot.row = winner;
                slot.provenance = row.provenance;
                slot.seq = seq_of(&slot.row);
            } else {
                join_fields(&mut slot.row, &row.row);
                if outcome_half {
                    join_outcome(&mut slot.row, &row.row);
                }
            }
        } else if outcome_half {
            // No begin to update: an end alone is not a display row.
            outcome.unmatched_ends += 1;
        } else {
            let mut row_value = row.row.clone();
            stamp(&mut row_value, row.source, row.provenance);
            by_key.insert(key, slots.len());
            slots.push(Slot {
                row: row_value,
                provenance: row.provenance,
                seq: seq_of(&row.row),
            });
        }
    }
    outcome.rows = slots.into_iter().map(|slot| slot.row).collect();
    outcome
}

/// The stable cross-source order key (master §4.3): source rank first, that source's own seq,
/// then `at_ms` and `ts` strictly as ties inside one source. Unknown sources sort last.
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) fn order_key(row: &Value) -> (u8, u64, u64, String) {
    let rank = row
        .get("source")
        .and_then(Value::as_str)
        .and_then(RowSource::parse)
        .map_or(100, RowSource::rank);
    let ts = row
        .get("ts")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    (rank, seq_of(row), at_of(row), ts)
}

/// Sort merged rows by [`order_key`]. The sort is stable, so equal keys keep ingestion order.
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) fn sort_merged(rows: &mut [Value]) {
    rows.sort_by_key(order_key);
}
