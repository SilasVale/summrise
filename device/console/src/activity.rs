//! The live activity in words: one sentence per event.
//!
//! The audit index records codes — a tool name, a status, an error kind — because it is a file a
//! machine reads. A person watching the console needs language, and the wording has to be the
//! console's, not the page's: two pages that say two different things about one call is how a
//! dashboard starts lying. Every event the live stream carries therefore gets its `sentence` here.
//!
//! Nothing in this module invents an event: it describes the call the console just proxied, from
//! that call's own arguments. When a call names no arguments it says less rather than guessing, and
//! when a tool has no template yet it says `Used \`tool.name\`` instead of pretending to know what
//! the tool did.
//!
//! It also hosts the Ops merge substrate (master §4.3): device record/journal rows and console
//! activity rows are joined on `trace.call` **per call** (or on `boot.seq`, heartbeat step, frame
//! id where there is no call), deduplicated at ingestion, and ordered by `(source_rank, seq)` with
//! `at_ms` only as a tie inside one source. Every returned row is a real input row; a begin/end
//! pair collapses into one row and an end with no begin is not turned into an outcome row.

use std::cmp::Ordering;
use std::collections::HashMap;

use serde::Serialize;
use serde_json::{json, Value};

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

/// The longest piece of caller data quoted into a sentence.
const EXCERPT: usize = 64;

/// A short, single-line excerpt of caller data: no newlines, no control characters, bounded.
fn excerpt(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|character| {
            if character.is_control() || character == '\n' || character == '\r' {
                ' '
            } else {
                character
            }
        })
        .collect();
    let trimmed = flat.trim();
    if trimmed.chars().count() <= EXCERPT {
        return trimmed.to_owned();
    }
    let cut: String = trimmed.chars().take(EXCERPT - 1).collect();
    format!("{cut}…")
}

fn quoted(key: &str, arguments: &Value) -> Option<String> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(excerpt)
}

fn number(key: &str, arguments: &Value) -> Option<u64> {
    arguments.get(key).and_then(Value::as_u64)
}

/// Human bytes: `12 B`, `1.2 kB`, `3.4 MB`.
fn bytes(count: u64) -> String {
    if count < 1_000 {
        format!("{count} B")
    } else if count < 1_000_000 {
        format!("{:.1} kB", count as f64 / 1_000.0)
    } else {
        format!("{:.1} MB", count as f64 / 1_000_000.0)
    }
}

/// Tool names the registry no longer declares but a device on an older release can still report.
///
/// A name listed here is an alias, not a current tool: its sentence in [`describe`] is kept only
/// because a shipped device can still send it, and the comment beside the name says which release
/// last declared it. The list is empty: every template that named a tool outside the registry
/// (`files.delete`, `system.restart`, …) named a tool no release ever declared, so none was kept.
#[cfg(test)]
const ALIASES: &[&str] = &[];

/// A human sentence for one live call.
pub(crate) fn describe(tool: &str, arguments: &Value) -> String {
    match tool {
        "files.read" => match quoted("path", arguments) {
            Some(path) => format!("Read `{path}`"),
            None => "Read a file".to_owned(),
        },
        "files.write" => {
            let path = quoted("path", arguments).unwrap_or_else(|| "a file".to_owned());
            match arguments.get("content").and_then(Value::as_str) {
                Some(content) => format!("Wrote `{path}` ({})", bytes(content.len() as u64)),
                None => format!("Wrote `{path}`"),
            }
        }
        "files.list" => match quoted("path", arguments) {
            Some(path) => format!("Listed `{path}`"),
            None => "Listed a folder".to_owned(),
        },
        "files.mkdir" => match quoted("path", arguments) {
            Some(path) => format!("Created the folder `{path}`"),
            None => "Created a folder".to_owned(),
        },
        "terminal.create" => match quoted("shell", arguments) {
            Some(shell) => format!("Opened a terminal with `{shell}`"),
            None => "Opened a terminal session".to_owned(),
        },
        "terminal.write" => match quoted("data", arguments) {
            Some(data) => format!("Typed `{data}` into a terminal"),
            None => "Typed into a terminal".to_owned(),
        },
        "terminal.read" => match number("wait_ms", arguments) {
            Some(wait) if wait > 0 => "Waited for a terminal's output".to_owned(),
            _ => "Read a terminal's output".to_owned(),
        },
        "terminal.resize" => "Resized a terminal".to_owned(),
        "terminal.close" => "Closed a terminal session".to_owned(),
        "terminal.list" => "Listed the terminal sessions".to_owned(),
        // The goal itself is a claim and renders with its author elsewhere; this sentence is the
        // record line's verb, not a restatement of what the client said about itself.
        "terminal.goal" => match quoted("action", arguments).as_deref() {
            Some("clear") => "Cleared the session's goal".to_owned(),
            _ => "Set the session's goal".to_owned(),
        },
        // The purpose is a claim and renders as the group's header, not in the call's verb; the
        // sentence says only that the unit of work opened (or ended), never restating the client.
        "txn.begin" => "Began a transaction".to_owned(),
        "txn.commit" => "Committed a transaction".to_owned(),
        "txn.abort" => "Aborted a transaction".to_owned(),
        "terminal.screen" => match number("lines", arguments) {
            Some(lines) if lines > 0 => format!("Read the last {lines} lines of a terminal"),
            _ => "Read the end of a terminal's output".to_owned(),
        },
        "runs.exec" => match quoted("command", arguments) {
            Some(command) => match arguments.get("args").and_then(Value::as_array) {
                Some(args) if !args.is_empty() => {
                    let joined: Vec<String> =
                        args.iter().filter_map(Value::as_str).map(excerpt).collect();
                    format!("Ran `{command} {}`", joined.join(" "))
                }
                _ => format!("Ran `{command}`"),
            },
            None => "Ran a command".to_owned(),
        },
        "runs.list" => "Read the run history".to_owned(),
        "runs.get" => "Read one run's record".to_owned(),
        // A read-only check of the executor's live state. It neither starts a run nor reports a
        // result of its own, so no execution or success wording belongs here.
        "runs.status" => "Checked a run's status".to_owned(),
        "state.get" => "Read the machine's state".to_owned(),
        "journal.get" => "Read the machine's journal".to_owned(),
        "journal.read" => "Read the machine's record".to_owned(),
        "journal.day" => "Counted the machine's day".to_owned(),
        "screen.capture" => "Took a screenshot of the screen".to_owned(),
        "system.process_list" => "Listed the machine's processes".to_owned(),
        "system.process_kill" => {
            match quoted("name", arguments).or_else(|| quoted("pid", arguments)) {
                Some(target) => format!("Stopped `{target}`"),
                None => "Stopped a process".to_owned(),
            }
        }
        "system.net_test" => match quoted("host", arguments) {
            Some(host) => format!("Tested the connection to `{host}`"),
            None => "Tested a connection".to_owned(),
        },
        "browser.list" => "Listed the browser's pages".to_owned(),
        "browser.open" => match quoted("url", arguments) {
            Some(url) => format!("Opened `{url}` in the browser"),
            None => "Opened a browser page".to_owned(),
        },
        "browser.navigate" => match quoted("url", arguments) {
            Some(url) => format!("Went to `{url}`"),
            None => "Navigated the browser".to_owned(),
        },
        "browser.eval" => "Ran a script in the browser".to_owned(),
        "browser.screenshot" => "Took a screenshot of a browser page".to_owned(),
        "browser.cast" => "Took a frame of a live browser page".to_owned(),
        "browser.close" => "Closed a browser page".to_owned(),
        "browser.shutdown" => "Stopped the browser".to_owned(),
        // A forward rule is the console's own subject, so the sentence names the RULE, not the
        // mechanism. The reader of an activity line wants to know which rule changed, and
        // `quoted("name", …)` is what carries that when the arguments have it. **THE PANEL DOES NOT
        // DRAW THESE ROWS** — this comment used to say it did, and the console's Machine tab
        // (`ForwardRules.tsx`) is where they actually are.
        "forward.add" => match quoted("name", arguments) {
            Some(name) => format!("Forwarded a route as `{name}`"),
            None => "Added a forward rule".to_owned(),
        },
        "forward.remove" => match quoted("name", arguments) {
            Some(name) => format!("Removed the forward rule `{name}`"),
            None => "Removed a forward rule".to_owned(),
        },
        "forward.list" => "Listed the forward rules".to_owned(),
        "monitor.add" => "Added a watch".to_owned(),
        "monitor.remove" => "Removed a watch".to_owned(),
        "monitor.list" => "Listed the watched targets".to_owned(),
        "monitor.probe" => "Probed a watched target".to_owned(),
        "monitor.status" => "Read a watch's status".to_owned(),
        "memory.append" => "Wrote a memory entry".to_owned(),
        "memory.update" => match quoted("id", arguments) {
            Some(id) => format!("Rewrote memory entry `{id}`"),
            None => "Rewrote a memory entry".to_owned(),
        },
        "memory.delete" => match quoted("id", arguments) {
            Some(id) => format!("Deleted memory entry `{id}`"),
            None => "Deleted a memory entry".to_owned(),
        },
        "memory.search" => match quoted("query", arguments) {
            Some(query) => format!("Searched its memory for `{query}`"),
            None => "Searched its memory".to_owned(),
        },
        "memory.list" => "Read its memory".to_owned(),
        "memory.export" => "Exported its memory".to_owned(),
        "plugins.list" => "Listed the plugins".to_owned(),
        "plugins.inspect" => match quoted("path", arguments) {
            Some(path) => format!("Checked the plugin folder `{path}`"),
            None => "Checked a plugin folder".to_owned(),
        },
        "plugins.add" => match quoted("path", arguments) {
            Some(path) => format!("Installed the plugin `{path}`"),
            None => "Installed a plugin".to_owned(),
        },
        "plugins.remove" => match quoted("namespace", arguments) {
            Some(namespace) => format!("Removed the plugin `{namespace}`"),
            None => "Removed a plugin".to_owned(),
        },
        "plugins.restart" => match quoted("namespace", arguments) {
            Some(namespace) => format!("Restarted the plugin `{namespace}`"),
            None => "Restarted a plugin".to_owned(),
        },
        "plugins.logs" => match quoted("namespace", arguments) {
            Some(namespace) => format!("Read the log of plugin `{namespace}`"),
            None => "Read a plugin's log".to_owned(),
        },
        "host.facts" => "Read the machine's facts".to_owned(),
        "host.restart" => "Restarted the device's app".to_owned(),
        _ => format!("Used `{tool}`"),
    }
}

/// Whether a raw write carries text a person typed, judged before [`excerpt`] flattens it.
///
/// xterm sends the terminal's own reports through `onData` — `ESC[I` when the tab gains focus,
/// `ESC[O` when it loses it — and the cursor and function keys are escape sequences too. The
/// session must receive them (that is the terminal's job), but they are not keys a person typed. A
/// sequence's final byte is printable (`I`, `O`, `A`), so the sequence has to be removed whole
/// before asking whether the write has text at all; otherwise `ESC[I` reads as the keys `[I`. A
/// space is a keystroke; only control bytes without a printable remainder are not.
fn carries_typed_text(raw: &str) -> bool {
    let mut rest = raw;
    while let Some(character) = rest.chars().next() {
        if character == '\x1b' {
            rest = skip_escape(&rest[1..]);
        } else if character.is_control() {
            rest = &rest[character.len_utf8()..];
        } else {
            return true;
        }
    }
    false
}

/// Skips one escape sequence, given the text after its ESC.
///
/// The grammar is the input half of ANSI — CSI, SS3, OSC, the other string controls, and the
/// two-byte escapes — the same sequences the page's `typedText` removes.
fn skip_escape(rest: &str) -> &str {
    match rest.chars().next() {
        // CSI: parameter bytes 0x30–0x3f, intermediates 0x20–0x2f, then one final byte 0x40–0x7e.
        Some('[') => {
            let body = skip_bytes(&rest[1..], |byte| (0x30..=0x3f).contains(&byte));
            let body = skip_bytes(body, |byte| (0x20..=0x2f).contains(&byte));
            match body.as_bytes().first() {
                Some(&final_byte) if (0x40..=0x7e).contains(&final_byte) => &body[1..],
                // Without its final byte this is not a sequence the page would swallow whole
                // either: only the `ESC[` goes, and the bytes after it are read as text.
                _ => &rest[1..],
            }
        }
        // SS3: one final byte, used by the application cursor and function keys.
        Some('O') => match rest.as_bytes().get(1) {
            Some(&final_byte) if (0x40..=0x7e).contains(&final_byte) => &rest[2..],
            _ => &rest[1..],
        },
        // OSC ends at BEL or ST; the other string controls (DCS, SOS, PM, APC) end at ST.
        Some(']') => skip_osc(&rest[1..]),
        Some('P' | 'X' | '^' | '_') => skip_control_string(&rest[1..]),
        // Any other escape: optional intermediates, then one optional final byte. A character
        // outside both ranges (a multi-byte one, say) stays and is read as text.
        Some(_) => {
            let body = skip_bytes(rest, |byte| (0x20..=0x2f).contains(&byte));
            match body.as_bytes().first() {
                Some(&final_byte) if (0x40..=0x7e).contains(&final_byte) => &body[1..],
                _ => body,
            }
        }
        None => rest,
    }
}

/// Skips the run of ASCII bytes `allowed` accepts; the run always ends on a character boundary.
fn skip_bytes(rest: &str, allowed: impl Fn(u8) -> bool) -> &str {
    let count = rest
        .as_bytes()
        .iter()
        .take_while(|&&byte| allowed(byte))
        .count();
    &rest[count..]
}

/// An OSC payload runs to BEL or ST; an ESC that starts no ST is left for the next sequence.
fn skip_osc(rest: &str) -> &str {
    let end = rest.find(['\x07', '\x1b']).unwrap_or(rest.len());
    let tail = &rest[end..];
    if let Some(after) = tail.strip_prefix('\x07') {
        after
    } else {
        tail.strip_prefix("\x1b\\").unwrap_or(tail)
    }
}

/// A DCS/SOS/PM/APC payload runs to ST; an unterminated one takes the rest of the write.
fn skip_control_string(rest: &str) -> &str {
    match rest.find('\x1b') {
        Some(index) => {
            let tail = &rest[index..];
            tail.strip_prefix("\x1b\\").unwrap_or(tail)
        }
        None => "",
    }
}

/// The evidence for one call: the few facts the page can show when a row is opened.
///
/// Only what the caller themselves sent, bounded and flattened — never the device's whole answer.
/// A tool with nothing worth showing returns `None` rather than an empty object, so the page can say
/// "this row has no evidence" instead of drawing an empty panel.
pub(crate) fn detail(tool: &str, arguments: &Value) -> Option<Value> {
    let text = |key: &str| {
        arguments
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(excerpt)
    };
    let mut out = serde_json::Map::new();
    match tool {
        "runs.exec" => {
            if let Some(command) = text("command") {
                out.insert("command".to_owned(), json!(command));
            }
            let args: Vec<String> = arguments
                .get("args")
                .and_then(Value::as_array)
                .map(|list| list.iter().filter_map(Value::as_str).map(excerpt).collect())
                .unwrap_or_default();
            if !args.is_empty() {
                out.insert("args".to_owned(), json!(args));
            }
            if let Some(timeout) = arguments.get("timeout_ms").and_then(Value::as_u64) {
                out.insert("timeout_ms".to_owned(), json!(timeout));
            }
        }
        "files.read" | "files.write" | "files.list" | "files.mkdir" => {
            if let Some(path) = text("path") {
                out.insert("path".to_owned(), json!(path));
            }
            if let Some(content) = arguments.get("content").and_then(Value::as_str) {
                out.insert("bytes".to_owned(), json!(content.len()));
            }
        }
        "terminal.create" => {
            if let Some(shell) = text("shell") {
                out.insert("shell".to_owned(), json!(shell));
            }
        }
        "terminal.write" => {
            if let Some(id) = text("id") {
                out.insert("session".to_owned(), json!(id));
            }
            // The raw write decides whether there was a keystroke; sanitizing first would turn
            // `ESC[I` into `[I` and record a focus report as typed text. The session stays.
            if let Some(raw) = arguments
                .get("data")
                .and_then(Value::as_str)
                .filter(|raw| carries_typed_text(raw))
            {
                out.insert("input".to_owned(), json!(excerpt(raw)));
            }
        }
        "terminal.read" | "terminal.resize" | "terminal.close" => {
            if let Some(id) = text("id") {
                out.insert("session".to_owned(), json!(id));
            }
        }
        "terminal.goal" => {
            if let Some(id) = text("id") {
                out.insert("session".to_owned(), json!(id));
            }
        }
        "txn.begin" => {
            if let Some(session) = text("session") {
                out.insert("session".to_owned(), json!(session));
            }
        }
        "browser.open" | "browser.navigate" => {
            if let Some(url) = text("url") {
                out.insert("url".to_owned(), json!(url));
            }
        }
        "system.net_test" => {
            if let Some(host) = text("host") {
                out.insert("host".to_owned(), json!(host));
            }
        }
        "memory.search" => {
            if let Some(query) = text("query") {
                out.insert("query".to_owned(), json!(query));
            }
        }
        _ => {}
    }
    // **THE ROW'S OWN FIELDS, NOT THE TOOL'S ARGUMENTS.** The console copies the fields the ledger
    // groups by onto the row it publishes, so the page never parses a command line or a request body
    // to decide what a row belongs to. Its class is not copied here: the device's live feed carries
    // the closed set's answer (`row_kind`), and an older console row is classified from the fields
    // it does carry rather than from a kind this build would have to guess.
    let action = arguments.get("action").and_then(Value::as_str);
    if let Some(txn) = text("txn") {
        out.insert("txn".to_owned(), json!(txn));
    }
    if tool == "txn.begin" {
        if let Some(purpose) = text("purpose") {
            out.insert("purpose".to_owned(), json!(purpose));
        }
    }
    let goal = match tool {
        "terminal.goal" => match action {
            Some("set") => text("goal").map(|goal| json!(goal)),
            Some("clear") => Some(Value::Null),
            _ => None,
        },
        "txn.begin" => text("goal").map(|goal| json!(goal)),
        _ => None,
    };
    if let Some(goal) = goal {
        out.insert("goal".to_owned(), goal);
    }
    if out.is_empty() {
        None
    } else {
        Some(Value::Object(out))
    }
}

/// A human sentence for one stored audit line, when the event's arguments are no longer available.
///
/// The snapshot that opens the live stream comes from the audit file, which never carried bodies, so
/// the sentence is the generic one for that kind. A live event always uses [`describe`] with the
/// call's own arguments instead of this.
pub(crate) fn line_sentence(line: &Value) -> String {
    let kind = line.get("kind").and_then(Value::as_str).unwrap_or("event");
    let tool = line.get("tool").and_then(Value::as_str);
    let status = line.get("status").and_then(Value::as_u64).unwrap_or(0);
    let failed = status >= 400;
    match kind {
        "mcp" => match tool {
            // A stored line has no arguments, so it gets the template's own generic sentence — never
            // the raw tool name, which is the index's language and not a person's.
            Some(tool) if failed => format!("`{tool}` failed"),
            Some(tool) => describe(tool, &Value::Null),
            None if failed => "A tools request failed".to_owned(),
            None => "Listed the machine's tools".to_owned(),
        },
        "grant" => "Issued a grant".to_owned(),
        "token" => "Issued a client token".to_owned(),
        "token_revoke" => "Revoked a client token".to_owned(),
        "register" => "A machine registered".to_owned(),
        "enroll" => "Created an enrollment code".to_owned(),
        // The channel's two boundaries are console facts, not calls; the audit table still draws
        // them, so they get a sentence a person reads rather than the generic operator action.
        "device" => match tool {
            Some(crate::audit::DEVICE_LEFT) => "The channel closed".to_owned(),
            Some(crate::audit::DEVICE_JOINED) => "The channel opened".to_owned(),
            _ => "The channel changed".to_owned(),
        },
        // A failed poll is a row the Activity Table draws; its sentence says who was reading and
        // that the read failed, so a reconnect window does not read as the AI's refusal.
        "poll" => match tool {
            Some(tool) if failed => format!("The console's `{tool}` poll failed"),
            Some(tool) => format!("The console polled `{tool}`"),
            None if failed => "A console poll failed".to_owned(),
            None => "The console polled the machine".to_owned(),
        },
        "denied" => match tool {
            Some(tool) => format!("Refused `{tool}`"),
            None => "Refused a request".to_owned(),
        },
        _ => "An operator action".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_read_names_the_file() {
        let sentence = describe("files.read", &json!({ "path": "notes/todo.md" }));
        assert_eq!(sentence, "Read `notes/todo.md`");
    }

    /// **THE FORWARD SENTENCES NAME THE RULE, WHICH IS THE ONLY THING IN THE LINE WORTH READING.**
    /// `Used \`forward.add\`` would tell an operator that something was forwarded and nothing else;
    /// the name is what the panel and the rule table identify the row by, so it is what the line
    /// carries — and the no-argument form must still be a sentence rather than an empty tick.
    ///
    /// MUTATION (run, not asserted): with the `quoted("name", …)` arm replaced by the flat sentence
    /// (the shape `Used \`forward.add\`` has), this went `left: "Added a forward rule"` against
    /// `right: "Forwarded a route as \`work\`"`. Restored, it is green.
    #[test]
    fn a_forward_line_names_the_rule_that_changed() {
        assert_eq!(
            describe(
                "forward.add",
                &json!({ "name": "work", "listen": "1.2.3.4:443" })
            ),
            "Forwarded a route as `work`"
        );
        // A rule added without a name cannot happen through the tool (the schema requires one), but
        // `describe` is also the READER of old log lines, where the arguments are whatever was
        // written then — so the no-argument form is a sentence too.
        assert_eq!(
            describe("forward.add", &Value::Null),
            "Added a forward rule"
        );
        assert_eq!(
            describe("forward.remove", &json!({ "name": "work" })),
            "Removed the forward rule `work`"
        );
        assert_eq!(
            describe("forward.remove", &Value::Null),
            "Removed a forward rule"
        );
        assert_eq!(
            describe("forward.list", &Value::Null),
            "Listed the forward rules"
        );
    }

    #[test]
    fn a_run_names_the_command_and_its_arguments() {
        let sentence = describe(
            "runs.exec",
            &json!({ "command": "cargo", "args": ["test", "-p", "console"] }),
        );
        assert_eq!(sentence, "Ran `cargo test -p console`");
    }

    #[test]
    fn a_write_says_how_much() {
        let sentence = describe(
            "files.write",
            &json!({ "path": "a.txt", "content": "hello" }),
        );
        assert_eq!(sentence, "Wrote `a.txt` (5 B)");
    }

    #[test]
    fn caller_data_is_flattened_and_bounded() {
        let sentence = describe(
            "terminal.write",
            &json!({ "data": "echo hello\r\necho there\r\necho and-a-very-long-line-that-goes-on-and-on-and-on-past-the-limit" }),
        );
        assert!(!sentence.contains('\n'), "{sentence}");
        assert!(!sentence.contains('\r'), "{sentence}");
        assert!(
            sentence.ends_with("…` into a terminal") || sentence.contains("…"),
            "{sentence}"
        );
    }

    #[test]
    fn a_call_without_arguments_says_less_rather_than_guessing() {
        assert_eq!(describe("files.read", &json!({})), "Read a file");
        assert_eq!(
            describe("runs.exec", &json!({ "command": "hostname" })),
            "Ran `hostname`"
        );
    }

    #[test]
    fn a_status_check_is_not_reported_as_a_run() {
        let sentence = describe("runs.status", &json!({ "id": "run-1" }));
        assert_eq!(sentence, "Checked a run's status");
        for word in ["Ran", "Executed", "Succeeded", "Completed"] {
            assert!(
                !sentence.contains(word),
                "a read-only check must not claim execution or success: {sentence}"
            );
        }
    }

    #[test]
    fn an_unknown_tool_is_named_not_invented() {
        assert_eq!(
            describe("plugins.install", &json!({})),
            "Used `plugins.install`"
        );
    }

    #[test]
    fn a_stored_line_gets_the_sentence_for_its_tool_not_a_raw_name() {
        assert_eq!(
            line_sentence(&json!({ "kind": "mcp", "tool": "runs.exec", "status": 200 })),
            "Ran a command"
        );
        assert_eq!(
            line_sentence(&json!({ "kind": "mcp", "tool": "host.facts", "status": 200 })),
            "Read the machine's facts"
        );
    }

    #[test]
    fn a_stored_line_gets_the_generic_sentence_for_its_kind() {
        assert_eq!(
            line_sentence(&json!({ "kind": "mcp", "tool": "terminal.list", "status": 200 })),
            "Listed the terminal sessions"
        );
        assert_eq!(
            line_sentence(&json!({ "kind": "mcp", "tool": "runs.exec", "status": 500 })),
            "`runs.exec` failed"
        );
        assert_eq!(
            line_sentence(&json!({ "kind": "grant", "status": 200 })),
            "Issued a grant"
        );
        assert_eq!(
            line_sentence(&json!({
                "kind": "poll",
                "tool": "terminal.read",
                "status": 503,
                "detail": "device reconnecting",
            })),
            "The console's `terminal.read` poll failed"
        );
    }

    #[test]
    fn a_channel_boundary_is_a_sentence_not_a_tool_call() {
        // The audit table draws the boundary lines even though the timeline hides them, so their
        // sentence names the channel rather than borrowing the tool template's "Used …".
        assert_eq!(
            line_sentence(&json!({ "kind": "device", "tool": "device.left", "status": 200 })),
            "The channel closed"
        );
        assert_eq!(
            line_sentence(&json!({ "kind": "device", "tool": "device.joined", "status": 200 })),
            "The channel opened"
        );
    }

    /// The tool names `describe` has a sentence for, read from this module's own source.
    ///
    /// The registry walk proves every declared tool gets a sentence (the fallback would show). This
    /// helper tests the other direction, which a `match` cannot enumerate at run time: the block
    /// between `describe` and `detail` holds only the template table, so a lowercase literal with a
    /// dot or a slash there is a tool name.
    fn sentence_names() -> Vec<&'static str> {
        const SOURCE: &str = include_str!("activity.rs");
        let start = SOURCE
            .find("pub(crate) fn describe")
            .expect("describe is in this file");
        let rest = &SOURCE[start..];
        let end = rest
            .find("pub(crate) fn detail")
            .expect("detail follows describe");
        let table = &rest[..end];

        let mut names = Vec::new();
        let mut rest = table;
        while let Some(open) = rest.find('"') {
            let after = &rest[open + 1..];
            let Some(close) = after.find('"') else { break };
            let literal = &after[..close];
            let namespaced = (literal.contains('.') || literal.contains('/'))
                && literal.chars().all(|character| {
                    character.is_ascii_lowercase()
                        || character.is_ascii_digit()
                        || character == '_'
                        || character == '.'
                        || character == '/'
                });
            if namespaced {
                names.push(literal);
            }
            rest = &after[close + 1..];
        }
        names.sort_unstable();
        names.dedup();
        names
    }

    #[test]
    fn every_registry_tool_has_a_sentence() {
        let missing: Vec<&str> = summrise_core::registry::CAPABILITIES
            .iter()
            .flat_map(|capability| capability.tools)
            .filter(|tool| describe(tool.name, &Value::Null) == format!("Used `{}`", tool.name))
            .map(|tool| tool.name)
            .collect();
        assert!(
            missing.is_empty(),
            "these tools are declared by the registry but describe has no sentence for them: {missing:?}"
        );
    }

    #[test]
    fn every_sentence_names_a_declared_tool_or_a_marked_alias() {
        let sentences = sentence_names();
        let extra: Vec<&str> = sentences
            .iter()
            .copied()
            .filter(|name| summrise_core::registry::tool(name).is_none())
            .filter(|name| !ALIASES.contains(name))
            .collect();
        assert!(
            extra.is_empty(),
            "describe has sentences for tools the registry does not declare; delete them or add them to ALIASES with the release that last declared them: {extra:?}"
        );
        for alias in ALIASES {
            assert!(
                summrise_core::registry::tool(alias).is_none(),
                "`{alias}` is an alias but the registry still declares it"
            );
            assert!(
                sentences.contains(alias),
                "`{alias}` is an alias but describe has no sentence for it"
            );
        }
    }
}

#[cfg(test)]
mod detail_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_run_carries_its_command_and_arguments() {
        let detail = detail(
            "runs.exec",
            &json!({ "command": "cargo", "args": ["test", "-p", "console"] }),
        )
        .expect("a run has evidence");
        assert_eq!(detail["command"], json!("cargo"));
        assert_eq!(detail["args"], json!(["test", "-p", "console"]));
    }

    #[test]
    fn a_file_carries_its_path_and_size() {
        let detail = detail(
            "files.write",
            &json!({ "path": "a.txt", "content": "hello" }),
        )
        .unwrap();
        assert_eq!(detail["path"], json!("a.txt"));
        assert_eq!(detail["bytes"], json!(5));
    }

    #[test]
    fn a_terminal_write_carries_the_session_and_the_input() {
        let detail = detail(
            "terminal.write",
            &json!({ "id": "session-2", "data": "npm test" }),
        )
        .unwrap();
        assert_eq!(detail["session"], json!("session-2"));
        assert_eq!(detail["input"], json!("npm test"));
    }

    #[test]
    fn a_focus_report_keeps_the_session_but_records_no_input() {
        for data in ["\u{1b}[I", "\u{1b}[O"] {
            let detail = detail(
                "terminal.write",
                &json!({ "id": "session-1", "data": data }),
            )
            .expect("the session is still evidence");
            assert_eq!(detail["session"], json!("session-1"));
            assert!(
                detail.get("input").is_none(),
                "{data:?} is a focus report, not a keystroke: {detail}"
            );
        }
    }

    #[test]
    fn a_space_only_write_still_records_an_input() {
        let detail = detail("terminal.write", &json!({ "id": "session-1", "data": " " }))
            .expect("the session is still evidence");
        assert_eq!(detail["session"], json!("session-1"));
        // `excerpt` trims the write, so the recorded text is empty — the same evidence the console
        // wrote before this change; only control-only writes stop producing an `input`.
        assert_eq!(detail["input"], json!(""));
    }

    #[test]
    fn a_tool_with_nothing_to_show_has_no_evidence() {
        assert!(detail("tools/list", &json!({})).is_none());
    }

    /// **THE PAGE GROUPS BY THE ROW, NOT BY THE CALL'S ARGUMENTS.** The evidence carries the row's
    /// own fields — its class, its transaction, its purpose, its goal — so the ledger's grouping
    /// never has to parse a command line or trust a request body.
    #[test]
    fn a_transaction_begin_carries_the_row_fields_the_page_groups_by() {
        let detail = detail(
            "txn.begin",
            &json!({
                "session": "session-1",
                "purpose": "verify the suite",
                "goal": "ship the spine"
            }),
        )
        .expect("a transaction begin has row fields");
        assert_eq!(detail["session"], json!("session-1"));
        assert_eq!(detail["purpose"], json!("verify the suite"));
        assert_eq!(detail["goal"], json!("ship the spine"));
    }

    /// A goal row carries the sentence it set or the plain fact that it cleared one. `null` is the
    /// clear, not an empty string, so the page can draw the divider where the record changed.
    #[test]
    fn a_goal_row_carries_the_goal_or_the_clear() {
        let set = detail(
            "terminal.goal",
            &json!({ "id": "session-1", "action": "set", "goal": "ship the spine" }),
        )
        .expect("a set goal is a row field");
        assert_eq!(set["session"], json!("session-1"));
        assert_eq!(set["goal"], json!("ship the spine"));

        let clear = detail(
            "terminal.goal",
            &json!({ "id": "session-1", "action": "clear" }),
        )
        .expect("a cleared goal is a row field");
        assert_eq!(clear["goal"], Value::Null);
    }

    #[test]
    fn an_explicit_transaction_reaches_the_row() {
        let detail = detail(
            "files.write",
            &json!({ "path": "a.txt", "content": "hi", "txn": "txn-3" }),
        )
        .expect("the path is evidence");
        assert_eq!(detail["txn"], json!("txn-3"));
    }

    #[test]
    fn an_ending_row_carries_the_transaction_it_ends() {
        let detail = detail("txn.commit", &json!({ "txn": "txn-3" }))
            .expect("the transaction is the row's evidence");
        assert_eq!(detail["txn"], json!("txn-3"));
    }

    /// A tool with nothing to show still has no evidence: copying row fields did not turn every
    /// call into an empty panel the page would have to draw.
    #[test]
    fn a_tool_with_no_row_field_still_has_no_evidence() {
        assert!(detail("tools/list", &json!({})).is_none());
        assert!(detail("plugins.install", &json!({})).is_none());
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    fn merge_row(source: RowSource, provenance: Provenance, row: Value) -> MergeRow {
        MergeRow {
            source,
            provenance,
            row,
        }
    }

    #[test]
    fn provenance_has_exactly_three_legal_values() {
        for (raw, expected) in [
            ("recorded", Provenance::Recorded),
            ("reported", Provenance::Reported),
            ("relayed", Provenance::Relayed),
        ] {
            assert_eq!(Provenance::parse(raw), Some(expected));
            assert_eq!(Provenance::parse(raw).map(Provenance::as_str), Some(raw));
        }
        for illegal in ["executed", "RECORDED", "recorded ", "", "device", "null"] {
            assert_eq!(Provenance::parse(illegal), None, "illegal label {illegal}");
            assert_eq!(Provenance::from_row(&json!({ "lifecycle": illegal })), None);
        }
        assert_eq!(
            Provenance::from_row(&json!({ "provenance": "relayed" })),
            Some(Provenance::Relayed)
        );
    }

    #[test]
    fn a_call_pair_and_its_console_copy_are_one_row() {
        let begin = json!({
            "v": 1, "seq": 1, "type": "call.started", "at_ms": 10,
            "trace": { "call": "console-c1" }, "payload": { "door": "console" }
        });
        let end = json!({
            "seq": 2, "type": "call.finished", "at_ms": 20,
            "trace": { "call": "console-c1" }, "status": 200,
            "payload": { "ok": true, "duration_ms": 7 }
        });
        let console = json!({
            "ts_ms": 11, "kind": "mcp", "trace": "console-c1",
            "sentence": "Used `host.facts`"
        });
        let outcome = merge_rows(&[
            merge_row(RowSource::DeviceJournal, Provenance::Recorded, begin),
            merge_row(RowSource::DeviceJournal, Provenance::Recorded, end),
            merge_row(RowSource::ConsoleAudit, Provenance::Relayed, console),
        ]);
        assert_eq!(outcome.rows.len(), 1, "one call is one display row");
        assert_eq!(outcome.duplicates, 2);
        assert_eq!(outcome.unmatched_ends, 0);
        assert_eq!(outcome.rejected, 0);
        assert_eq!(outcome.rows[0]["lifecycle"], json!("recorded"));
        assert_eq!(outcome.rows[0]["source"], json!("device_journal"));
        assert_eq!(outcome.rows[0]["payload"]["ok"], json!(true));
        assert_eq!(outcome.rows[0]["payload"]["door"], json!("console"));
        assert_eq!(outcome.rows[0]["sentence"], json!("Used `host.facts`"));
        assert_eq!(outcome.rows[0]["type"], json!("call.started"));
        assert_eq!(
            outcome.rows[0]["seq"],
            json!(1),
            "the begin keeps the row's clock"
        );
    }

    #[test]
    fn an_end_without_a_begin_earns_no_outcome_row() {
        let outcome = merge_rows(&[merge_row(
            RowSource::DeviceJournal,
            Provenance::Recorded,
            json!({ "seq": 4, "type": "call.finished", "trace": { "call": "c4" } }),
        )]);
        assert!(outcome.rows.is_empty());
        assert_eq!(outcome.unmatched_ends, 1);
    }

    #[test]
    fn boot_seq_dedups_within_a_source() {
        let outcome = merge_rows(&[
            merge_row(
                RowSource::DeviceAudit,
                Provenance::Recorded,
                json!({
                    "boot": "b1", "seq": 7, "type": "StdoutChunk", "offset": 1
                }),
            ),
            merge_row(
                RowSource::DeviceAudit,
                Provenance::Recorded,
                json!({
                    "boot": "b1", "seq": 7, "type": "StdoutChunk", "note": "same source"
                }),
            ),
            merge_row(
                RowSource::ConsoleAudit,
                Provenance::Relayed,
                json!({
                    "boot": "b1", "seq": 7, "type": "StdoutChunk", "sentence": "Console copy"
                }),
            ),
            merge_row(
                RowSource::DeviceAudit,
                Provenance::Recorded,
                json!({
                    "boot": "b2", "seq": 7, "type": "StdoutChunk", "offset": 2
                }),
            ),
        ]);
        assert_eq!(
            outcome.rows.len(),
            3,
            "master §4.3 keys on <source>:<boot>:<seq>: a boot change or a different source is a different row"
        );
        assert_eq!(outcome.duplicates, 1);
        assert_eq!(outcome.rows[0]["note"], json!("same source"));
        assert_eq!(outcome.rows[0]["lifecycle"], json!("recorded"));
        assert_eq!(outcome.rows[1]["sentence"], json!("Console copy"));
        assert_eq!(outcome.rows[2]["boot"], json!("b2"));
    }

    #[test]
    fn illegal_provenance_and_keyless_rows_are_rejected_not_padded() {
        let outcome = merge_rows(&[
            merge_row(
                RowSource::ConsoleAudit,
                Provenance::Relayed,
                json!({ "trace": { "call": "c1" }, "lifecycle": "executed" }),
            ),
            merge_row(
                RowSource::DeviceJournal,
                Provenance::Recorded,
                json!({ "type": "Metric", "payload": {} }),
            ),
        ]);
        assert!(outcome.rows.is_empty());
        assert_eq!(outcome.rejected, 2);
    }

    #[test]
    fn no_row_is_invented_by_a_merge() {
        let inputs = [
            json!({ "seq": 1, "type": "call.started", "trace": { "call": "c1" }, "marker": "a" }),
            json!({ "seq": 2, "type": "call.finished", "trace": { "call": "c1" }, "marker": "b" }),
            json!({ "seq": 3, "type": "Metric", "marker": "c" }),
        ];
        let outcome = merge_rows(
            &inputs
                .iter()
                .map(|row| merge_row(RowSource::DeviceJournal, Provenance::Recorded, row.clone()))
                .collect::<Vec<_>>(),
        );
        let markers: Vec<&str> = inputs
            .iter()
            .map(|input| input["marker"].as_str().expect("a real row has a marker"))
            .collect();
        let kinds: Vec<&str> = inputs
            .iter()
            .map(|input| input["type"].as_str().expect("a real row has a kind"))
            .collect();
        for row in &outcome.rows {
            // A collapsed row may carry the begin's kind and the end's marker: every field still
            // comes from a real input, and no output row corresponds to a fabricated event.
            assert!(markers.contains(&row["marker"].as_str().expect("a real marker")));
            assert!(kinds.contains(&row["type"].as_str().expect("a real kind")));
        }
        assert_eq!(
            outcome.rows.len(),
            2,
            "the call pair collapsed; the metric stayed"
        );
    }

    #[test]
    fn source_rank_beats_clock_skew_and_seq_ties_use_the_clock() {
        let mut rows = vec![
            json!({ "source": "console_audit", "seq": 1, "at_ms": 100, "id": "console" }),
            json!({ "source": "device_journal", "seq": 2, "at_ms": 9_000, "id": "dev2" }),
            json!({ "source": "device_journal", "seq": 1, "at_ms": 9_001, "id": "dev1" }),
            json!({ "source": "device_journal", "seq": 3, "at_ms": 900, "id": "late" }),
            json!({ "source": "device_journal", "seq": 3, "at_ms": 100, "id": "early" }),
        ];
        sort_merged(&mut rows);
        let ids: Vec<&str> = rows.iter().map(|row| row["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            vec!["dev1", "dev2", "early", "late", "console"],
            "seq orders one source, an equal seq uses that source's clock, and a skewed console clock never reorders"
        );
    }

    #[test]
    fn an_id_alone_collapses_its_begin_and_late_end() {
        let outcome = merge_rows(&[
            merge_row(
                RowSource::DeviceJournal,
                Provenance::Recorded,
                json!({ "id": "e1", "kind": "TxnBegin", "at_ms": 1, "purpose": "work" }),
            ),
            merge_row(
                RowSource::DeviceJournal,
                Provenance::Recorded,
                json!({ "id": "e1", "kind": "TxnEnd", "at_ms": 2, "status": "ok" }),
            ),
        ]);
        assert_eq!(outcome.rows.len(), 1, "master §4.1 id is the collapse key");
        assert_eq!(outcome.unmatched_ends, 0);
        assert_eq!(outcome.rows[0]["kind"], json!("TxnBegin"));
        assert_eq!(outcome.rows[0]["status"], json!("ok"));
    }

    #[test]
    fn recorded_beats_a_later_relayed_copy_for_truth() {
        let outcome = merge_rows(&[
            merge_row(
                RowSource::ConsoleAudit,
                Provenance::Relayed,
                json!({ "trace": { "call": "c1" }, "seq": 10, "sentence": "console copy" }),
            ),
            merge_row(
                RowSource::DeviceJournal,
                Provenance::Recorded,
                json!({ "trace": { "call": "c1" }, "seq": 2, "payload": { "ok": true } }),
            ),
        ]);
        assert_eq!(outcome.rows.len(), 1);
        assert_eq!(outcome.duplicates, 1);
        assert_eq!(outcome.rows[0]["lifecycle"], json!("recorded"));
        assert_eq!(outcome.rows[0]["payload"]["ok"], json!(true));
        assert_eq!(
            outcome.rows[0]["sentence"],
            json!("console copy"),
            "the losing copy enriches the winning row without adding one"
        );
    }
}
