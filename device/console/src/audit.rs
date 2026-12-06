//! The operator-action index at `<data>/audit.db`.
//!
//! One line per **authenticated** action: `{"ts_ms","kind","device_id?","status","detail?","tool?","token_id?","caller?","actor?"}`.
//! `kind` is a closed set — `enroll`, `register`, `grant`, `token`, `token_revoke`, `auth`, `mcp`,
//! `device` for a channel's own boundary, `poll` for a failed read the console's own poller made,
//! and `denied` for a refusal of a request whose caller proved a credential. A successful poll is
//! not a line at all: it is a read of the same screen the console already shows, and writing it
//! would make the record mostly the console talking to itself. A failed poll stays a line so the
//! operator can see it in the Activity Table, but `poll` is not the AI's work: it is counted apart
//! and excluded from every `failed` count. `status` is the console's outcome code: the HTTP status a
//! refusal produced, `200` for an answer that crossed as a success (a channel boundary, a JSON-RPC
//! error envelope), and `424` for a tool that answered with its own failure (`isError`, or a run
//! that exited non-zero) — the record's verdict, not always the code the caller's HTTP exchange
//! carried.
//! `detail` is a short reason: the console's wire error code for a refusal, or the device's
//! JSON-RPC error code when it answered with one, or a bounded tool reason. `tool` is the JSON-RPC
//! tool name for a `tools/call`, and only the name — except on a `device` line, where it names the
//! boundary (`device.joined` / `device.left`): the arguments are the operator's data and never reach
//! this file. `token_id` is the permanent token *record's* id when a token authenticated an MCP call
//! — never the `srm_` secret; the grant path, the operator's own `/mcp` route and every non-token
//! action write no field. `txn` is the transaction the console attached to a call it made on a
//! person's behalf; it is the row field both surfaces group by, and it is absent where there is no
//! transaction to name — an exempt tool, a client token's call the console only forwarded, or a
//! device that records none ("not recorded", never an invented id).
//!
//! `caller` is the **audience** of a proxied call, and it is not `token_id`: the operator session on
//! `/mcp` and the terminal stream are the console's own reads, `/mcp/:id` and `/mcp/all` are an AI
//! client's calls, and a grant on the standard route is a client with no token record at all. Only a
//! call the console proxied writes the field; an operator action (a grant, a token, a sign-in) has
//! no caller, and a line written before this field existed has none either — the page treats both
//! as "not a client's call", never as one. A channel boundary writes `console`: it is a fact the
//! console observed, and it must never be counted as a client's call.
//!
//! A request that fails authentication never reaches this file. Those refusals are an
//! unauthenticated caller's to generate at will, so they live in [`crate::denials`], rate-limited
//! and capped on their own; an unauthenticated flood therefore cannot rotate the audit history
//! away. Registration is the one proof outside an operator session: a registration that passes its
//! code and signature is an authenticated action, and a failed one is a denial.
//!
//! **No payload body is ever written.** The JSON-RPC request and response are the operator's data;
//! the index records that the exchange happened and whether it succeeded, never what it contained.
//! The one exception the design allows is the numeric error code, which is a fact about the exchange
//! and not its content.
//!
//! The record is capped at [`AUDIT_MAX_BYTES`]: retention prunes the oldest rows, so a flood
//! shortens the history but never splits it across files a reader has to stitch together. The
//! discipline is [`JsonLines`]'s.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::Value;

use crate::jsonl::JsonLines;
use crate::workspace::{WorkspaceId, WS_AUDIT_DENIED};

/// The audit record's retention budget: the rows' JSON bytes.
pub(crate) const AUDIT_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// How many of the audit's newest lines `/fleet` reads: the absences and each machine's day both
/// come from this one window.
///
/// A device that has been away for hours leaves its two lines at the head of the file until its
/// neighbours push them back; 2,000 lines is days of one machine's traffic and hours of a busy
/// fleet's. The bound is the cost of `/fleet`: one read, one pass, no growing map.
pub(crate) const FLEET_WINDOW: usize = 2000;

/// How many lines the calendar-day read examines before it gives up and says so.
///
/// The measured record holds 28,056 lines over 14 days and 2,017 from one local midnight to 21:23,
/// so the bound is more than a day and a night of the busiest fleet observed. It exists because a
/// day read runs on every `/fleet` poll: 50,000 lines is the most one read may cost, and a file that
/// reaches it reports `bounded` rather than passing a partial day off as the whole day.
pub(crate) const DAY_SCAN_LIMIT: usize = 50_000;

/// The tool name a channel's close writes. A boundary is not a tool call: the name is the marker
/// the page recognises, and the line's `kind` is `device`, never `mcp`.
pub(crate) const DEVICE_LEFT: &str = "device.left";

/// The tool name a channel's open writes.
pub(crate) const DEVICE_JOINED: &str = "device.joined";

/// The old file name; the record is its `audit.db` sibling, imported once.
const AUDIT_FILE: &str = "audit.jsonl";

/// Who made a call the console proxied.
///
/// The route is the fact: `/mcp` is the operator's own page on the operator session, and
/// `/terminal/:device/:session/stream` reads for that page; `/mcp/:id` and `/mcp/all` are an AI
/// client that presented a grant or a token. It is deliberately not derived from `token_id`: a grant
/// on the standard route is a client with no token record, and the operator's `/mcp` carries none
/// either, so the token id alone cannot tell the two audiences apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Caller {
    /// The console itself: the operator page's `/mcp` calls, and the terminal stream's reads.
    Console,
    /// An AI client holding a grant or a permanent token.
    Client,
}

/// One audit line.
///
/// The absence of a body field is the design: the struct cannot carry one even by accident.
#[derive(Serialize)]
pub(crate) struct Entry<'a> {
    /// The console's clock when the action finished, in Unix milliseconds.
    pub(crate) ts_ms: u64,
    /// `enroll`, `register`, `grant`, `token`, `token_revoke`, `auth`, `mcp`, `device`, `poll`
    /// or `denied`. A `poll` line is a failed console poll; a successful one is not written.
    pub(crate) kind: &'static str,
    /// The device the action names, in canonical lowercase hex, when it names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) device_id: Option<&'a str>,
    /// The console's outcome code: the status a refusal produced, `200` for an answer, or `424`
    /// for a tool-level failure that MCP carried inside a 200 result.
    pub(crate) status: u16,
    /// Why, for a refusal, a device error or a tool-level failure: a short reason, never a body.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) detail: Option<&'a str>,
    /// The tool a `tools/call` named, or the boundary a `device` line names (`device.left` /
    /// `device.joined`). The name is an authorization fact; the arguments are a body.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tool: Option<&'a str>,
    /// The transaction the call rode, when the console attached one. It is the row field the page
    /// groups by, and it joins this line to the device's own `txn.begin`/`call.*` rows. Absent on an
    /// exempt tool, on a client token's call the console only forwarded, and on an older device that
    /// records no transactions — the page reads both as "not recorded", never as a transaction.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) txn: Option<&'a str>,
    /// The permanent token record that authenticated this call, by id — never the secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) token_id: Option<&'a str>,
    /// The audience of a proxied call, or `console` on a channel boundary. Absent on operator
    /// actions and on lines older than the field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) caller: Option<Caller>,
    /// The machine journal's `seq` for this call's outcome half, when the device named one.
    ///
    /// §4.2's other half: the trace joins the two records, and this is *where* in the machine's
    /// journal the joined call sits. Absent on operator actions, on exchanges that never reached the
    /// machine, and on lines written before the field existed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) machine_seq: Option<u64>,
    /// The `trace.call` of the proxied exchange this line records, when it records one.
    ///
    /// §4.2's join: the device journal's `call.started` and `call.finished|denied` carry the same
    /// value, so a reader pairs the two records on it instead of comparing two clocks. A line that
    /// proxied nothing — a grant, a token, a sign-in, a channel boundary — has none, and neither
    /// does a line written before this field existed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) trace: Option<&'a str>,
    /// The authenticated principal the console derived for this action, when it derived one:
    /// `session`, `access:<email>` or `proxy:<login>`.
    ///
    /// This is attribution from the verified credential, never from a request header or body: a
    /// caller that names itself in `trace`, a viewer header or a payload cannot write itself here.
    /// Absent on lines older than the field and on lines with no principal to name (the console's
    /// own polls, a device's channel boundary, an unauthenticated refusal in the denial log).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) actor: Option<&'a str>,
}

/// One absence the audit proves: the moment the device's channel came back, and how long it was
/// gone. The two names are the two a fleet row compares — the duration and the return.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Absence {
    pub(crate) away_ms: u64,
    pub(crate) back_at_ms: u64,
    /// Where the fact came from: `console` is a frame-to-frame pair this console wrote, `device`
    /// is the device's own measurement of a gap this console never paired. An absence is never an
    /// estimate, so one of those two proofs is required to build one at all.
    pub(crate) source: &'static str,
}

/// The largest device-reported gap the console believes: 30 days.
pub(crate) const MAX_CHANNEL_GAP_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// A device's gap claim for one join generation, held only in the console process.
///
/// It is derived at read time rather than written as an audit row: the device's `Instant` is not a
/// moment on this console's clock, so persisting it would invent a fact the audit cannot prove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DeviceGapClaim {
    pub(crate) generation: u64,
    pub(crate) gap_ms: u64,
    pub(crate) joined_at_ms: u64,
}

/// Read a device's optional `channel_gap_ms` without ever inventing a gap.
///
/// Only a positive unsigned integer at most [`MAX_CHANNEL_GAP_MS`] is believed. A negative,
/// fractional, string, null, zero, overflowing or stale value is indistinguishable from an absent
/// field to an older device, so all of them fall through rather than becoming a duration.
pub(crate) fn parse_channel_gap_ms(value: Option<&Value>) -> Option<u64> {
    let gap = value?.as_u64()?;
    (gap > 0 && gap <= MAX_CHANNEL_GAP_MS).then_some(gap)
}

/// Merge process-local device claims into the audit's paired absences.
///
/// A console pair is an observed frame-to-frame fact and wins; a device gap fills only the device
/// with no pair in this window. The audit row shape and the console's pair derivation are untouched.
pub(crate) fn merge_device_gaps(
    absences: &mut HashMap<String, Absence>,
    claims: &HashMap<String, DeviceGapClaim>,
) {
    for (device, claim) in claims {
        if absences.contains_key(device) {
            continue;
        }
        absences.insert(
            device.clone(),
            Absence {
                away_ms: claim.gap_ms,
                back_at_ms: claim.joined_at_ms,
                source: "device",
            },
        );
    }
}

/// What the newest audit window proves about devices' channel boundaries.
///
/// `last_outages` is the absence that ended; `last_lefts` is the silence that has not. The two are
/// read from the same window in one file read, so a fleet response cannot pair a return from one
/// generation with a close from another. `activity` is the same window's join/leave tally, so a
/// count and the absence it sits beside cannot come from two different reads either.
#[derive(Debug, Default)]
pub(crate) struct Boundaries {
    /// Each device's newest completed absence.
    pub(crate) last_outages: HashMap<String, Absence>,
    /// Each device's newest `device.left` that no `device.joined` has closed: the start of the
    /// silence it is still in. Omitted for a device whose newest boundary is a join.
    pub(crate) last_lefts: HashMap<String, u64>,
    /// How many joins and leaves each device had in this window.
    pub(crate) activity: HashMap<String, ChannelActivity>,
}

/// How many channel boundaries one device had in the fleet's newest window.
///
/// `joined` counts every `device.joined` and `left` every `device.left` in the same lines the
/// absence pair is derived from: the console's own record of how often it accepted the channel and
/// how often it wrote the close. A retry the console accepted is a join even when no left was
/// written (the live socket was replaced), so the two numbers are a tally of boundaries, not a
/// drop count. A device with no boundary in the window is absent from the map, never a zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChannelActivity {
    pub(crate) joined: u64,
    pub(crate) left: u64,
}

/// What one read of the newest audit window proves about the fleet: the channel boundaries.
///
/// One read serves every row, so two rows cannot pair boundaries from two different generations of
/// the file, and `/fleet` pays one window read whatever the fleet's size. The day is a separate
/// read ([`Audit::day`]): it starts at midnight, not at this window's oldest line.
#[derive(Debug, Default)]
pub(crate) struct FleetWindow {
    pub(crate) boundaries: Boundaries,
    /// How many lines the read returned, and the moments their two ends carry.
    pub(crate) read: WindowFacts,
}

/// What one window read held: its length and the span between its newest and oldest moments.
///
/// **THE COUNT IS THE READ'S OWN LENGTH, NEVER THE CAP.** [`FLEET_WINDOW`] is how many lines the
/// read asks for, not necessarily how many it returns: a file shorter than the cap is a smaller
/// window, and serving the cap beside a tally taken from fewer lines made the sentence's window
/// disagree with its own trace — the measured page said 2,000 lines beside a 1,000-line window
/// (task 76). The span is `newest_ts_ms - oldest_ts_ms` over the same lines, so a join/leave tally
/// can be read as a rate; a window whose newest or oldest line carries no `ts_ms` has no span to
/// state, and the page then says only the lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WindowFacts {
    /// The lines the read returned, at most [`FLEET_WINDOW`].
    pub(crate) lines: usize,
    /// The newest line's moment minus the oldest line's, when both carry one.
    pub(crate) span_ms: Option<u64>,
}

impl WindowFacts {
    /// The facts of one newest-first window read.
    fn of(lines: &[Value]) -> WindowFacts {
        let moment = |line: &Value| line.get("ts_ms").and_then(Value::as_u64);
        let newest = lines.first().and_then(moment);
        let oldest = lines.last().and_then(moment);
        WindowFacts {
            lines: lines.len(),
            span_ms: newest
                .zip(oldest)
                .map(|(newest, oldest)| newest.saturating_sub(oldest)),
        }
    }
}

/// What one calendar day holds, split by who can be proven to have made each line.
///
/// The four buckets and their failures are the page's: client calls, the console's own reads, failed
/// polls, and the lines no caller was recorded for. `client_calls` and `failed` are the two `/fleet`
/// serves; the rest are Activity's sentence, counted here once so the page and the fleet cannot use
/// two rules for the same day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DayBuckets {
    /// Lines a client made: `caller: "client"`, or a token with no caller.
    pub(crate) client_calls: u64,
    /// The client calls above whose exchange failed (status 400+, `ok: false`, or a JSON-RPC error).
    pub(crate) failed: u64,
    /// The console's own reads: `caller: "console"` and not a failed poll.
    pub(crate) console: u64,
    /// The console's reads that failed.
    pub(crate) console_failed: u64,
    /// Failed console polls: rows the table draws, no failure count includes them.
    pub(crate) poll: u64,
    /// The failed polls above (every poll in the audit is a failure: a successful one is not written).
    pub(crate) poll_failed: u64,
    /// Real lines with no caller and no token to prove a client made them.
    pub(crate) unattributed: u64,
    /// The unattributed lines that failed.
    pub(crate) unattributed_failed: u64,
}

/// One read of the audit for a local calendar day.
///
/// The numbers come from the day, not from the newest `FLEET_WINDOW` lines: a count that is derived
/// from a sliding window shrinks while the day is still running, because the window's oldest line is
/// newer than midnight (measured on DESKTOP-14RJCR8: `554 calls · 53 failed`, then half an hour later
/// `529 calls · 53 failed`). Starting at the day's own midnight fixes that rule.
///
/// **A COMPLETE DAY READ CANNOT DECREASE WHILE THE DAY RUNS.** New lines are appended after the ones
/// already counted and are at or after midnight, so the scan sees at least everything the previous
/// scan saw; only a rotation takes the day's earlier lines out of `audit.jsonl`, and that is reported
/// as `since` rather than served as a whole day. The line bound is the one other way the read can be
/// partial, and it says `bounded` when it happens.
#[derive(Debug, Default)]
pub(crate) struct DayRead {
    /// **THE MIDNIGHT THIS READ CUT AT, IN UNIX MILLISECONDS (the forty-fourth list).** The page's
    /// timeline groups its rows into days at the BROWSER's midnight and this read cuts at the CONSOLE
    /// HOST's, so the two agree only when both are the same zone — true of the operator's own machine
    /// and false for any other browser. The answer publishes the moment it used, so the page can cut
    /// its labels at the same one instead of inferring it from the reader's clock.
    pub(crate) day_start_ms: u64,
    /// The whole file's day, including lines that name no device (operator actions).
    pub(crate) all: DayBuckets,
    /// Each device's day. A device appears only when the day holds a line naming it.
    pub(crate) devices: HashMap<String, DayBuckets>,
    /// The local time the read's coverage starts at, when midnight is older than the file (a
    /// rotation, or a console that started after midnight). `None` means the scan reached midnight
    /// and the day is whole.
    pub(crate) since_ms: Option<u64>,
    /// The scan hit [`DAY_SCAN_LIMIT`] before midnight: the counts are the newest lines only.
    pub(crate) bounded: bool,
    /// Lines the scan examined; the read's cost, reported rather than guessed.
    pub(crate) lines_read: usize,
}

/// One read of the audit for a chosen time range, `[from_ms, to_ms)`.
///
/// The range is a slice of the **current file**, read by the day's backwards scan: newest first,
/// stopping at the first line older than `from_ms`, bounded at [`DAY_SCAN_LIMIT`]. A range that
/// starts before the current file does is partial, and a scan the line bound stopped before `from_ms`
/// is partial too; both are stated rather than padded.
#[derive(Debug, Default)]
pub(crate) struct RangeRead {
    /// The lines whose moment falls in `[from_ms, to_ms)`, newest first.
    pub(crate) lines: Vec<Value>,
    /// The moment the read's coverage starts at, when the current file starts after `from_ms` (a
    /// rotation, or a console that started later). `None` means the scan proved the range's start.
    pub(crate) since_ms: Option<u64>,
    /// The scan hit [`DAY_SCAN_LIMIT`] before reaching `from_ms`: the answer is the file's newest
    /// lines only.
    pub(crate) bounded: bool,
    /// Lines the scan examined; the read's cost, reported rather than guessed.
    pub(crate) lines_read: usize,
}

/// The append-only audit index; the denial log reuses [`Entry`] as its line shape.
///
/// Cheap to clone: the console's `Inner` and the channel registry hold the same file and the same
/// live stream, so a channel boundary is appended by the process that saw it, not queued through a
/// second writer.
#[derive(Clone)]
pub(crate) struct Audit {
    file: std::sync::Arc<JsonLines>,
    /// Every line as it is appended, for the live activity stream.
    ///
    /// A broadcast and not a queue: a page that falls behind is told it lagged and asks for the file's
    /// newest lines again, instead of the console holding a per-subscriber backlog nobody bounded.
    live: tokio::sync::broadcast::Sender<Value>,
    /// The Ops frame namespace. Gap markers and Ops event frames go **only** here: `PageSource`
    /// follows `live`, so a gap must never reach a legacy activity subscriber. Own queue of
    /// [`OPS_SUBSCRIBER_CAPACITY`] frames per Ops viewer (backend §2 backpressure).
    ops_live: tokio::sync::broadcast::Sender<Value>,
    /// The newest relayed device events, so a page that reconnects with a `Last-Event-ID` can be
    /// handed what it missed instead of only a snapshot. Bounded: a device event older than this is
    /// still in the device's journal, but the console does not ask for it during S1.
    ///
    /// It lives here because device events already travel through [`Audit::publish`]: the page's
    /// reconnect buffer is a property of the stream the page follows, not of the channel registry.
    /// Shared by every clone, like the broadcast.
    recent_device_events: std::sync::Arc<Mutex<VecDeque<Value>>>,
    /// The Ops replay ring. Separate from `recent_device_events` on purpose: the legacy
    /// `Last-Event-ID` path keeps its silent 512-row window, while Ops rows evicted here produce an
    /// explicit `gap`. Shared by every clone, like the legacy buffer.
    ops_replay: std::sync::Arc<Mutex<OpsReplayBuffer>>,
    /// Which workspace owns each device's journal. A cursor is served only to that workspace.
    /// Owners are in-process facts, never written into an audit line or an error.
    owners: Arc<Mutex<HashMap<String, WorkspaceId>>>,
    /// This store's pre-Task-8 namespace: an in-memory sentinel, not the persisted
    /// `workspace.json` identity. The legacy cursor uses it so its path is unchanged until
    /// Task 8 serves foreign callers through `events_after_for`.
    #[allow(dead_code)] // legacy local-namespace cursor wrapper
    local: WorkspaceId,
}

/// How many appended lines the live stream may carry before a slow subscriber is told it lagged.
pub(crate) const LIVE_AUDIT_CAPACITY: usize = 256;

/// How many relayed device events the page's reconnect buffer keeps.
pub(crate) const DEVICE_EVENT_REPLAY_CAPACITY: usize = 512;

/// The Ops replay ring's cap (backend §2: device events 512). Eviction here is never silent: it
/// emits a `gap` with the evicted sequence, a count and a reason.
pub(crate) const OPS_REPLAY_CAPACITY: usize = DEVICE_EVENT_REPLAY_CAPACITY;

/// The per-subscriber queue cap (backend §2 backpressure, 256). M0-T4 owns the queues; this is
/// the shared bound and is the existing `LIVE_AUDIT_CAPACITY`, not a second number to keep in sync.
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) const OPS_SUBSCRIBER_CAPACITY: usize = LIVE_AUDIT_CAPACITY;

/// How many explicit gaps the ring remembers for a snapshot. Older gaps are coalesced into the
/// next one, never dropped without a count.
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) const OPS_GAP_HISTORY_CAPACITY: usize = LIVE_AUDIT_CAPACITY;

/// Why a device journal cursor was refused before any buffered event was read.
///
/// `Copy + Eq` so Task 8 can match it in a handler and map the single arm to `WS_AUDIT_DENIED`.
/// The code is a wire constant; no owner id or event body is carried.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum AuditDenied {
    /// The calling workspace does not own the device whose journal is being replayed.
    WorkspaceDenied(&'static str),
}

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

/// A resume cursor. The canonical header is
/// `ops:<source>:<epoch>:<boot>:<device>:<seq>` (`-` for absent epoch/boot/device); the legacy
/// `device:<device>:<seq>` form is accepted so old `Last-Event-ID` values still resume. The cursor
/// carries `(source, epoch, boot, device, seq)` per master §4.3, never a bare timestamp, and the
/// device is **in** the cursor so a plain `ops_resume` cannot serve another machine's rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) struct LastEventId {
    pub(crate) source: String,
    pub(crate) epoch: Option<String>,
    pub(crate) boot: Option<String>,
    pub(crate) device: Option<String>,
    pub(crate) seq: u64,
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl LastEventId {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        if let Some(rest) = raw.strip_prefix("ops:") {
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() != 5 {
                return None;
            }
            let optional = |part: &str| (part != "-").then(|| part.to_owned());
            return Some(LastEventId {
                source: parts[0].to_owned(),
                epoch: optional(parts[1]),
                boot: optional(parts[2]),
                device: optional(parts[3]),
                seq: parts[4].parse().ok()?,
            });
        }
        if let Some(rest) = raw.strip_prefix("device:") {
            let parts: Vec<&str> = rest.split(':').collect();
            if parts.len() != 2 {
                return None;
            }
            return Some(LastEventId {
                source: "device_journal".to_owned(),
                device: Some(parts[0].to_owned()),
                seq: parts[1].parse().ok()?,
                ..Default::default()
            });
        }
        None
    }

    /// The cursor a real row carries, or `None` when it cannot be paged by sequence.
    pub(crate) fn from_row(row: &Value) -> Option<Self> {
        let event = row
            .get("device_event")
            .and_then(|v| v.get("event"))
            .unwrap_or(row);
        let seq = event
            .get("seq")
            .and_then(Value::as_u64)
            .or_else(|| row.get("seq").and_then(Value::as_u64))
            .or_else(|| row.get("machine_seq").and_then(Value::as_u64))?;
        let device = row
            .get("device_event")
            .and_then(|v| v.get("device"))
            .and_then(Value::as_str)
            .or_else(|| row.get("device_id").and_then(Value::as_str))
            .or_else(|| row.get("device").and_then(Value::as_str));
        let text = |value: Option<&Value>| {
            value.and_then(|v| match v {
                Value::String(raw) => Some(raw.clone()),
                Value::Number(number) => Some(number.to_string()),
                _ => None,
            })
        };
        Some(LastEventId {
            source: row
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("device_journal")
                .to_owned(),
            epoch: text(row.get("epoch").or_else(|| event.get("epoch"))),
            boot: text(row.get("boot").or_else(|| event.get("boot"))),
            device: device.map(str::to_owned),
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

    fn reread(&self) -> String {
        match &self.device {
            Some(device) => format!("/ops/query?after={}&device={device}", self.to_header()),
            None => format!("/ops/query?after={}", self.to_header()),
        }
    }
}

/// What a resume answered: only real buffered rows, explicit gaps, and the next cursor.
#[derive(Clone, Debug, Default, PartialEq)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) struct OpsReplay {
    pub(crate) events: Vec<Value>,
    pub(crate) gaps: Vec<GapEvent>,
    pub(crate) newest: Option<String>,
    /// A malformed `Last-Event-ID` is reported, never treated as "no cursor" and served a snapshot.
    pub(crate) rejected_cursor: bool,
    /// Gap markers folded into others before this answer; 0 when every gap was still distinct.
    pub(crate) coalesced_gaps: usize,
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
fn row_matches_device(row: &Value, device: Option<&str>) -> bool {
    let Some(device) = device else { return true };
    row.get("device_event")
        .and_then(|v| v.get("device"))
        .and_then(Value::as_str)
        .or_else(|| row.get("device_id").and_then(Value::as_str))
        .or_else(|| row.get("device").and_then(Value::as_str))
        == Some(device)
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
fn different_domain(left: Option<&str>, right: Option<&str>) -> bool {
    matches!((left, right), (Some(left), Some(right)) if left != right)
}

/// A bounded replay ring with honest eviction (backend §2: 512 device events, per-subscriber
/// queue 256, cursor resume, explicit `gap`). Rows without a sequence are not buffered: there is
/// no honest way to page them by `Last-Event-ID`.
#[derive(Debug)]
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
pub(crate) struct OpsReplayBuffer {
    rows: VecDeque<Value>,
    gaps: VecDeque<GapEvent>,
    capacity: usize,
    boot: Option<String>,
    epoch: Option<String>,
    last_seq: u64,
    evicted: u64,
    /// The newest evicted sequences, kept for exact range counts.
    evicted_seqs: VecDeque<u64>,
    /// Evictions older than `evicted_seqs` can still be counted: their exact count is remembered
    /// even though their individual seqs are not.
    evicted_truncated: u64,
    coalesced_gaps: usize,
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl OpsReplayBuffer {
    pub(crate) fn new(capacity: usize) -> Self {
        OpsReplayBuffer {
            rows: VecDeque::new(),
            gaps: VecDeque::new(),
            capacity: capacity.max(1),
            boot: None,
            epoch: None,
            last_seq: 0,
            evicted: 0,
            evicted_seqs: VecDeque::new(),
            evicted_truncated: 0,
            coalesced_gaps: 0,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn capacity(&self) -> usize {
        self.capacity
    }

    /// Fold an older gap into a new one when the history cap is reached. Range and count are
    /// **always** preserved; a differing reason is retained in `prior_reasons` rather than lost.
    fn record_gap(&mut self, mut gap: GapEvent, frames: &mut Vec<OpsFrame>) {
        if self.gaps.len() == OPS_GAP_HISTORY_CAPACITY {
            if let Some(old) = self.gaps.pop_front() {
                gap.from = gap.from.min(old.from);
                gap.to = gap.to.max(old.to);
                gap.count += old.count;
                gap.coalesced += old.coalesced + 1;
                if old.reason != gap.reason || old.source != gap.source {
                    gap.prior_reasons.push(old.reason);
                    gap.prior_reasons.extend(old.prior_reasons);
                }
            }
        }
        self.gaps.push_back(gap.clone());
        frames.push(OpsFrame::Gap(gap));
    }

    /// An explicit loss observation from the caller (heartbeat/relay). No row is invented: the
    /// count is zero and the range names the cursor at which the observation was made.
    pub(crate) fn note_gap(
        &mut self,
        reason: GapReason,
        source: &str,
        device: Option<&str>,
    ) -> GapEvent {
        let id = LastEventId {
            source: source.to_owned(),
            device: device.map(str::to_owned),
            seq: self.last_seq,
            ..Default::default()
        };
        let gap = GapEvent {
            from: id.seq,
            to: id.seq,
            count: 0,
            reason,
            source: id.source.clone(),
            boot: self.boot.clone(),
            reread: Some(id.reread()),
            coalesced: 0,
            prior_reasons: Vec::new(),
        };
        let mut frames = Vec::new();
        self.record_gap(gap, &mut frames);
        self.gaps.back().cloned().expect("the note was recorded")
    }

    /// Buffer one real Ops row. Returns gap frames in broadcast order; the row itself is sent by
    /// [`Audit::ops_publish`] through the legacy publish path, so its legacy shape is unchanged.
    pub(crate) fn push(&mut self, row: &Value) -> Vec<OpsFrame> {
        let Some(cursor) = LastEventId::from_row(row) else {
            return Vec::new();
        };
        let mut frames = Vec::new();
        let reset = different_domain(self.boot.as_deref(), cursor.boot.as_deref())
            || different_domain(self.epoch.as_deref(), cursor.epoch.as_deref());
        if reset {
            // Only the retained rows are dropped by the reset: evicted rows already had their own
            // gap, so counting them here would double-report the loss.
            let known = self.rows.len();
            self.record_gap(
                GapEvent {
                    from: 0,
                    to: cursor.seq.saturating_sub(1),
                    count: known,
                    reason: GapReason::JournalReset,
                    source: cursor.source.clone(),
                    boot: cursor.boot.clone(),
                    reread: Some(cursor.reread()),
                    coalesced: 0,
                    prior_reasons: Vec::new(),
                },
                &mut frames,
            );
            self.rows.clear();
            self.last_seq = 0;
            // Eviction counts belong to the boot that produced them: a new boot starts at zero.
            self.evicted = 0;
            self.evicted_seqs.clear();
            self.evicted_truncated = 0;
        }
        self.boot = cursor.boot.clone();
        self.epoch = cursor.epoch.clone();
        if cursor.seq <= self.last_seq && !reset {
            return frames; // a late duplicate cannot reorder the ring
        }
        while self.rows.len() >= self.capacity {
            let old = self.rows.pop_front().expect("the ring is at its cap");
            let old_seq = LastEventId::from_row(&old).map(|id| id.seq).unwrap_or(0);
            self.evicted += 1;
            self.evicted_seqs.push_back(old_seq);
            if self.evicted_seqs.len() > OPS_GAP_HISTORY_CAPACITY {
                self.evicted_seqs.pop_front();
                self.evicted_truncated += 1;
            }
            let reread = LastEventId {
                seq: old_seq,
                ..cursor.clone()
            }
            .reread();
            self.record_gap(
                GapEvent {
                    from: old_seq,
                    to: old_seq,
                    count: 1,
                    reason: GapReason::BroadcastLag,
                    source: cursor.source.clone(),
                    boot: cursor.boot.clone(),
                    reread: Some(reread),
                    coalesced: 0,
                    prior_reasons: Vec::new(),
                },
                &mut frames,
            );
        }
        self.rows.push_back(row.clone());
        self.last_seq = cursor.seq;
        frames
    }

    /// Replay rows strictly after `cursor`, oldest first. A cursor from another boot/epoch or
    /// behind the retained window gets an explicit gap and never a silently incomplete answer.
    pub(crate) fn resume(&self, cursor: Option<&LastEventId>, device: Option<&str>) -> OpsReplay {
        let device = device.or_else(|| cursor.and_then(|id| id.device.as_deref()));
        let mut gaps = Vec::new();
        let mut events = Vec::new();
        match cursor {
            None => {
                events.extend(
                    self.rows
                        .iter()
                        .filter(|row| row_matches_device(row, device))
                        .cloned(),
                );
                gaps.extend(self.gaps.iter().cloned());
            }
            Some(id) => {
                let reset = different_domain(self.boot.as_deref(), id.boot.as_deref())
                    || different_domain(self.epoch.as_deref(), id.epoch.as_deref());
                if reset {
                    gaps.push(GapEvent {
                        from: 0,
                        to: id.seq.saturating_sub(1),
                        count: self.rows.len(),
                        reason: GapReason::JournalReset,
                        source: id.source.clone(),
                        boot: id.boot.clone(),
                        reread: Some(id.reread()),
                        coalesced: 0,
                        prior_reasons: Vec::new(),
                    });
                    events.extend(
                        self.rows
                            .iter()
                            .filter(|row| row_matches_device(row, device))
                            .cloned(),
                    );
                } else {
                    let oldest = self
                        .rows
                        .front()
                        .and_then(|row| LastEventId::from_row(row).map(|id| id.seq))
                        .unwrap_or(self.last_seq.saturating_add(1));
                    let first_missing = id.seq.saturating_add(1);
                    if first_missing < oldest {
                        let last_missing = oldest - 1;
                        let known = self
                            .evicted_seqs
                            .iter()
                            .filter(|seq| **seq >= first_missing && **seq <= last_missing)
                            .count();
                        // Evictions older than the remembered seq window are still counted, so a
                        // very late resume cannot be told a smaller number than really happened.
                        let truncated = if self
                            .evicted_seqs
                            .front()
                            .is_some_and(|oldest| first_missing <= *oldest)
                        {
                            self.evicted_truncated as usize
                        } else {
                            0
                        };
                        gaps.push(GapEvent {
                            from: first_missing,
                            to: last_missing,
                            count: known + truncated,
                            reason: GapReason::BroadcastLag,
                            source: id.source.clone(),
                            boot: id.boot.clone(),
                            reread: Some(id.reread()),
                            coalesced: 0,
                            prior_reasons: Vec::new(),
                        });
                    } else if id.seq > self.last_seq {
                        gaps.push(GapEvent {
                            from: self.last_seq.saturating_add(1),
                            to: id.seq,
                            count: 0,
                            reason: GapReason::BroadcastLag,
                            source: id.source.clone(),
                            boot: id.boot.clone(),
                            reread: Some(id.reread()),
                            coalesced: 0,
                            prior_reasons: Vec::new(),
                        });
                    }
                    events.extend(
                        self.rows
                            .iter()
                            .filter(|row| {
                                row_matches_device(row, device)
                                    && LastEventId::from_row(row)
                                        .is_some_and(|found| found.seq > id.seq)
                            })
                            .cloned(),
                    );
                }
            }
        }
        let newest = self
            .rows
            .back()
            .and_then(LastEventId::from_row)
            .map(|id| id.to_header());
        OpsReplay {
            events,
            gaps,
            newest,
            rejected_cursor: false,
            coalesced_gaps: self.coalesced_gaps,
        }
    }
}

#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl Audit {
    /// The audit file under `data`, capped at `max_bytes`.
    pub(crate) fn new(data: &Path, max_bytes: u64) -> Audit {
        let (live, _) = tokio::sync::broadcast::channel(LIVE_AUDIT_CAPACITY);
        let (ops_live, _) = tokio::sync::broadcast::channel(OPS_SUBSCRIBER_CAPACITY);
        Audit {
            file: std::sync::Arc::new(JsonLines::new(data.join(AUDIT_FILE), max_bytes)),
            live,
            ops_live,
            recent_device_events: std::sync::Arc::new(Mutex::new(VecDeque::new())),
            ops_replay: std::sync::Arc::new(Mutex::new(OpsReplayBuffer::new(OPS_REPLAY_CAPACITY))),
            owners: Arc::new(Mutex::new(HashMap::new())),
            local: WorkspaceId::mint(),
        }
    }

    /// Append one line.
    ///
    /// The live stream is published by the caller, not here: the sentence a person reads needs the
    /// call's arguments, which this file must never hold. [`Audit::publish`] is the one door.
    pub(crate) async fn append(&self, entry: &Entry<'_>) -> bool {
        self.file.append(entry).await
    }

    /// Publish one live event (already humanised) to every open `/events`. No subscriber is fine: the
    /// stream is for whoever is watching, and nobody watching is not an error.
    ///
    /// A relayed device event is also remembered for the page's `Last-Event-ID` reconnect: the
    /// broadcast is not replayable, and the reconnect buffer is the page's history where the
    /// snapshot is not. Activity lines and a call's `started`/`finished` frames are broadcast only.
    pub(crate) fn publish(&self, value: Value) {
        if value.get("device_event").is_some() {
            let mut events = self
                .recent_device_events
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if events.len() == DEVICE_EVENT_REPLAY_CAPACITY {
                events.pop_front();
            }
            events.push_back(value.clone());
        }
        let _ = self.live.send(value);
    }

    /// Record which workspace owns a device's journal before any cursor is served.
    ///
    /// Task 8 calls this with the owner resolved from `DeviceRegistry::get_for`; until then a
    /// device with no recorded owner is adopted into the caller's workspace on its first read.
    /// Shared by every clone, like the replay buffer and the live stream.
    // Task 8 wires the only production caller; until then the ownership tests exercise it.
    pub(crate) fn admit_for(&self, device: &str, workspace: &WorkspaceId) {
        self.owners
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(device.to_owned(), *workspace);
    }

    /// The local workspace's buffered device events after `seq`, oldest first.
    ///
    /// The legacy cursor supplies this store's own namespace. It cannot be denied by construction:
    /// events published here are local and legacy devices are adopted into the local workspace.
    #[allow(dead_code)] // legacy local-namespace cursor wrapper
    pub(crate) fn events_after(&self, device: &str, seq: u64) -> Vec<Value> {
        self.events_after_for(device, seq, &self.local)
            .unwrap_or_default()
    }

    /// The buffered device events for one device after `seq`, oldest first, for `workspace`.
    ///
    /// A page that reconnects with `Last-Event-ID: device:<device>:<seq>` gets these before the live
    /// stream. Past the buffer the answer is a snapshot: S1 does not re-open the device journal.
    /// The ownership check precedes the read, so a foreign cursor returns only the denial code and
    /// no event bytes — no owner id and no body reaches the caller, an error or a log.
    pub(crate) fn events_after_for(
        &self,
        device: &str,
        seq: u64,
        workspace: &WorkspaceId,
    ) -> Result<Vec<Value>, AuditDenied> {
        {
            let mut owners = self
                .owners
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(owner) = owners.get(device) {
                if *owner != *workspace {
                    return Err(AuditDenied::WorkspaceDenied(WS_AUDIT_DENIED));
                }
            } else {
                owners.insert(device.to_owned(), *workspace);
            }
        }
        let events = self
            .recent_device_events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(events
            .iter()
            .filter(|value| {
                let event = &value["device_event"];
                event["device"].as_str() == Some(device)
                    && event["event"]["seq"].as_u64().is_some_and(|row| row > seq)
            })
            .cloned()
            .collect())
    }

    /// Follow the audit as it is written. Subscribe BEFORE reading the newest lines: a line written
    /// between the two would otherwise be in neither the snapshot nor the stream.
    pub(crate) fn follow(&self) -> tokio::sync::broadcast::Receiver<Value> {
        self.live.subscribe()
    }

    /// Follow Ops frames only. This receiver sees `{event:…}` and `{gap:{…}}` frames; a legacy
    /// [`Audit::follow`] receiver never sees either of those shapes from `ops_publish`.
    #[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
    pub(crate) fn follow_ops(&self) -> tokio::sync::broadcast::Receiver<Value> {
        self.ops_live.subscribe()
    }

    /// The newest `limit` lines, newest first.
    pub(crate) async fn newest(&self, limit: usize) -> Vec<Value> {
        self.file.newest(limit).await
    }

    /// The newest `limit` lines for a caller that cannot await.
    ///
    /// The page role's snapshot seam is synchronous, so it reads through here. The scan is
    /// [`Audit::newest`]'s — current file plus its one rotation, newest first — and only the read
    /// itself blocks.
    pub(crate) fn newest_blocking(&self, limit: usize) -> Vec<Value> {
        self.file.newest_blocking(limit)
    }

    /// The file this audit reads, its size and the moments its lines span, for the page's one
    /// source line.
    ///
    /// A fact about the reader, not about a window or a day: `/audit` answers lines and
    /// `/audit/day` answers a day, and neither can carry "which file is this" without making every
    /// answer about both.
    pub(crate) async fn source(&self) -> crate::jsonl::SourceFacts {
        self.file.source().await
    }

    /// The newest `limit` lines that name `device`, newest first.
    ///
    /// The filter is applied during the read, not to [`Audit::newest`]'s window: another machine's
    /// newer traffic must not shorten this machine's day.
    pub(crate) async fn newest_for(&self, device: &str, limit: usize) -> Vec<Value> {
        self.file
            .newest_matching(limit, |line| {
                line.get("device_id").and_then(Value::as_str) == Some(device)
            })
            .await
    }

    /// The channel boundaries every fleet row's absence reads, from ONE read of the newest
    /// [`FLEET_WINDOW`] lines, plus the lines and span that read actually held.
    ///
    /// The file is the record, not this process's memory: a console restarted while a device was
    /// away reads the close the dead process wrote and the open this one wrote, and the pair is the
    /// interval between them. The closing line also names the silence a still-away device is in,
    /// which is the newest evidence an offline row can be aged from. Both maps are built after the
    /// read returns, so the file's writer is not held while a fleet response is serialised.
    pub(crate) async fn fleet_window(&self) -> FleetWindow {
        let lines = self.file.newest(FLEET_WINDOW).await;
        FleetWindow {
            boundaries: boundaries_of(&lines),
            read: WindowFacts::of(&lines),
        }
    }

    /// The lines whose moment falls in `[from_ms, to_ms)`, newest first.
    ///
    /// The scan is [`Audit::day`]'s: the current file backwards, stopping at the first line older
    /// than `from_ms`, bounded by [`DAY_SCAN_LIMIT`]. A line exactly at `from_ms` belongs to the
    /// range; a line exactly at `to_ms` does not. The device filter is the caller's, applied after
    /// this read, exactly as `/audit/day?device=` selects a machine from the day it read.
    ///
    /// The current file only, deliberately: a range that starts before it is partial, and
    /// `since_ms` says where coverage starts instead of stitching the rotated generation into a
    /// whole the page cannot verify.
    pub(crate) async fn range(&self, from_ms: u64, to_ms: u64) -> RangeRead {
        self.range_with_limit(from_ms, to_ms, DAY_SCAN_LIMIT).await
    }

    /// [`Audit::range`] with the line bound injected, so a test can observe the bound without
    /// writing 50,000 lines.
    pub(crate) async fn range_with_limit(
        &self,
        from_ms: u64,
        to_ms: u64,
        limit: usize,
    ) -> RangeRead {
        let scan = self.file.newest_since(from_ms, limit).await;
        // The day read's rule, stated once: a scan that ran out of file or hit its bound never saw
        // a line older than `from_ms`, so its oldest line is where the coverage starts.
        let since_ms = if scan.exhausted || scan.bounded {
            scan.oldest_ts_ms.filter(|oldest| *oldest > from_ms)
        } else {
            None
        };
        RangeRead {
            lines: scan
                .lines
                .into_iter()
                // `to_ms` is exclusive. A line with no moment cannot be proven inside any range,
                // and is not served as if it were.
                .filter(|line| {
                    line.get("ts_ms")
                        .and_then(Value::as_u64)
                        .is_some_and(|ts_ms| ts_ms < to_ms)
                })
                .collect(),
            since_ms,
            bounded: scan.bounded,
            lines_read: scan.lines_read,
        }
    }

    /// The local calendar day's counts, from a backwards scan that stops at local midnight.
    ///
    /// This is the count `/fleet` and the hub's day sentence use: the day is the day, not whichever
    /// slice of it the newest window happens to hold. The scan is bounded by [`DAY_SCAN_LIMIT`] and
    /// by no I/O beyond the one file read every other audit reader pays.
    pub(crate) async fn day(&self, now_ms: u64) -> DayRead {
        self.day_with_limit(now_ms, DAY_SCAN_LIMIT).await
    }

    /// [`Audit::day`] with the line bound injected, so a test can observe the bound without writing
    /// 50,000 lines.
    pub(crate) async fn day_with_limit(&self, now_ms: u64, limit: usize) -> DayRead {
        let midnight_ms = local_day_start_ms(now_ms);
        let scan = self.file.newest_since(midnight_ms, limit).await;
        let mut all = DayBuckets::default();
        let mut devices: HashMap<String, DayBuckets> = HashMap::new();
        for line in &scan.lines {
            add_to_day(&mut all, line);
            if let Some(device) = line.get("device_id").and_then(Value::as_str) {
                add_to_day(devices.entry(device.to_owned()).or_default(), line);
            }
        }
        // A scan that ran out of file or hit its bound never saw a line older than midnight; its
        // oldest line is where the count starts, and the page says so instead of calling it the
        // whole day. A file whose first line is exactly midnight covers the whole day: there is no
        // today line it could have missed.
        let since_ms = if scan.exhausted || scan.bounded {
            scan.oldest_ts_ms.filter(|oldest| *oldest > midnight_ms)
        } else {
            None
        };
        DayRead {
            day_start_ms: midnight_ms,
            all,
            devices,
            since_ms,
            bounded: scan.bounded,
            lines_read: scan.lines_read,
        }
    }
}

/// The Ops surface's replay doors. These sit beside the legacy stream rather than replacing it:
/// `publish`/`events_after` keep their exact shape and silent 512-row window for old consumers.
#[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
impl Audit {
    /// Publish one Ops row: buffer it, emit any eviction `gap`, then send the row through the
    /// unchanged legacy stream. Returns the gaps so a caller can log them; never returns an event
    /// it invented. A row with no sequence is not buffered and produces no gap.
    pub(crate) fn ops_publish(&self, row: &Value) -> Vec<GapEvent> {
        let mut buffer = self
            .ops_replay
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let frames = buffer.push(row);
        drop(buffer);
        let gaps: Vec<GapEvent> = frames
            .iter()
            .filter_map(|frame| match frame {
                OpsFrame::Gap(gap) => Some(gap.clone()),
                OpsFrame::Event(_) => None,
            })
            .collect();
        // The legacy stream gets only the row, in its unchanged shape. Every Ops frame — gaps
        // included — stays in the Ops namespace, so `PageSource::follow()` cannot render a gap.
        self.publish(row.clone());
        for frame in frames {
            let _ = self.ops_live.send(frame.into_value());
        }
        let _ = self
            .ops_live
            .send(OpsFrame::Event(row.clone()).into_value());
        gaps
    }

    /// Emit an explicit loss marker from a caller that observed it (heartbeat lost, relay down).
    /// These are real observations, never inferred device rows, and they stay off the legacy stream.
    #[allow(dead_code)] // M0-T4 wires this Ops substrate door; a router-free lib build sees it unused.
    pub(crate) fn ops_note(
        &self,
        reason: GapReason,
        source: &str,
        device: Option<&str>,
    ) -> GapEvent {
        let mut buffer = self
            .ops_replay
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let gap = buffer.note_gap(reason, source, device);
        drop(buffer);
        let _ = self.ops_live.send(OpsFrame::Gap(gap.clone()).into_value());
        gap
    }

    /// Replay after a `Last-Event-ID` header. A malformed header is reported in
    /// [`OpsReplay::rejected_cursor`] and serves no snapshot silently.
    pub(crate) fn ops_resume(&self, last_event_id: Option<&str>) -> OpsReplay {
        self.ops_resume_for(last_event_id, None)
    }

    /// [`Audit::ops_resume`] with a device filter, for one machine's Ops view.
    pub(crate) fn ops_resume_for(
        &self,
        last_event_id: Option<&str>,
        device: Option<&str>,
    ) -> OpsReplay {
        let parsed = last_event_id.map(LastEventId::parse);
        let rejected_cursor = matches!(parsed, Some(None));
        let cursor = parsed.flatten();
        if rejected_cursor {
            return OpsReplay {
                rejected_cursor: true,
                ..Default::default()
            };
        }
        let buffer = self
            .ops_replay
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        buffer.resume(cursor.as_ref(), device)
    }

    /// The gaps the ring currently remembers, for a snapshot's `gaps:[{from,to}]` field.
    pub(crate) fn ops_gaps(&self) -> Vec<GapEvent> {
        let buffer = self
            .ops_replay
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        buffer.resume(None, None).gaps
    }
}

/// The console host's local midnight at or before `now_ms`, in Unix milliseconds.
///
/// The page's timeline cuts at the browser's local midnight and the console runs in the operator's
/// timezone (the measured host and browser are both Asia/Shanghai), so the server's local day is the
/// same cut. A DST transition can make a midnight nonexistent; `earliest` takes the first instant of
/// the day that exists rather than inventing one.
pub(crate) fn local_day_start_ms(now_ms: u64) -> u64 {
    use chrono::{Local, TimeZone};

    let Some(now) = Local.timestamp_millis_opt(now_ms as i64).single() else {
        return 0;
    };
    let Some(midnight) = now.date_naive().and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map(|midnight| midnight.timestamp_millis().max(0) as u64)
        .unwrap_or(0)
}

/// Both boundary maps from one window of lines, so the two derivations share their read.
fn boundaries_of(lines: &[Value]) -> Boundaries {
    Boundaries {
        last_outages: outages_from(lines),
        last_lefts: open_lefts_from(lines),
        activity: activity_from(lines),
    }
}

/// Each device's join/leave tally in `lines`.
///
/// [`boundary_events`] is the same parse the absences use, so a count cannot include a line the
/// absence read would not; a device with no boundary is absent from the map rather than present
/// with a zero the window cannot prove.
fn activity_from(lines: &[Value]) -> HashMap<String, ChannelActivity> {
    let mut activity = HashMap::new();
    for (device, events) in boundary_events(lines) {
        let mut counts = ChannelActivity::default();
        for (_, joined, _) in events {
            if joined {
                counts.joined += 1;
            } else {
                counts.left += 1;
            }
        }
        activity.insert(device.to_owned(), counts);
    }
    activity
}

/// The boundary events per device: `(ts_ms, joined, index in lines)`, newest first.
///
/// The shared first pass of the two derivations: both ask which boundary a device's window ends
/// with, and one parse keeps their tie rule identical.
fn boundary_events(lines: &[Value]) -> HashMap<&str, Vec<(u64, bool, usize)>> {
    let mut events: HashMap<&str, Vec<(u64, bool, usize)>> = HashMap::new();
    for (order, line) in lines.iter().enumerate() {
        let Some(device) = line.get("device_id").and_then(Value::as_str) else {
            continue;
        };
        let Some(ts_ms) = line.get("ts_ms").and_then(Value::as_u64) else {
            continue;
        };
        let joined = match line.get("tool").and_then(Value::as_str) {
            Some(DEVICE_JOINED) => true,
            Some(DEVICE_LEFT) => false,
            _ => continue,
        };
        events
            .entry(device)
            .or_default()
            .push((ts_ms, joined, order));
    }
    events
}

/// Oldest first. At one timestamp the later line in the file is the later event: `order` is
/// newest-first, so a smaller index is newer.
fn chronological(events: &mut [(u64, bool, usize)]) {
    events.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| right.2.cmp(&left.2)));
}

/// The completed absences in `lines`, newest line first.
///
/// A pair is a `device.joined` and the `device.left` immediately before it: the newest such join is
/// the return the fleet row reports. A join with another join before it is not an absence — the
/// channel was replaced while the device stayed up — and a left with no join after it is a device
/// that is still away. Ties are ordered by the line's position in the file, so a left appended after
/// a join it happened before (the two channel tasks race the writer) still pairs with that join.
fn outages_from(lines: &[Value]) -> HashMap<String, Absence> {
    let mut absences = HashMap::new();
    for (device, mut events) in boundary_events(lines) {
        chronological(&mut events);
        let Some(newest) = events.iter().rposition(|event| event.1) else {
            continue;
        };
        if newest == 0 {
            continue;
        }
        let (joined_ts, _, _) = events[newest];
        let (left_ts, joined_before, _) = events[newest - 1];
        if joined_before {
            continue;
        }
        absences.insert(
            device.to_owned(),
            Absence {
                away_ms: joined_ts.saturating_sub(left_ts),
                back_at_ms: joined_ts,
                source: "console",
            },
        );
    }
    absences
}

/// Each device's newest `device.left` that no `device.joined` after it closed: the start of the
/// silence it is still in.
///
/// A window whose newest boundary for a device is a join has no current silence — the close was
/// answered — and is omitted rather than serving the older left as if it were current. A device
/// with no boundary at all is omitted too.
fn open_lefts_from(lines: &[Value]) -> HashMap<String, u64> {
    let mut lefts = HashMap::new();
    for (device, mut events) in boundary_events(lines) {
        chronological(&mut events);
        if let Some((ts_ms, joined, _)) = events.last() {
            if !joined {
                lefts.insert(device.to_owned(), *ts_ms);
            }
        }
    }
    lefts
}

/// Whether a line is one of the console's channel boundaries rather than a call.
fn is_channel_boundary(line: &Value) -> bool {
    matches!(
        line.get("tool").and_then(Value::as_str),
        Some(DEVICE_JOINED | DEVICE_LEFT)
    )
}

/// Whether a line is a client's call, by the same proof the hub's day line and Activity's header
/// use.
///
/// `caller: "client"` is the console's own statement that an AI client made the call; a line with
/// no caller but a token is a client call from before the field existed (the live window at the
/// time of the fix held 908 caller-less lines, 376 of them with a token); `caller: "console"` is
/// never one, even if a token were to appear on it. A channel boundary is a fact about the machine
/// and a failed poll is the console retrying itself — neither is work.
fn is_client_call(line: &Value) -> bool {
    if is_channel_boundary(line) {
        return false;
    }
    if line.get("kind").and_then(Value::as_str) == Some("poll") {
        return false;
    }
    match line.get("caller").and_then(Value::as_str) {
        Some("client") => true,
        Some("console") => false,
        _ => line.get("token_id").and_then(Value::as_str).is_some(),
    }
}

/// Whether the exchange failed, by the page's rule: a status of 400 or above, the live stream's
/// explicit `ok: false` (a device's JSON-RPC error is carried inside an HTTP 200), or a JSON-RPC
/// error's detail on a stored line. The two shapes must count the same way.
fn day_failed(line: &Value) -> bool {
    line.get("status")
        .and_then(Value::as_u64)
        .is_some_and(|status| status >= 400)
        || line.get("ok") == Some(&Value::Bool(false))
        || line
            .get("detail")
            .and_then(Value::as_str)
            .is_some_and(|detail| detail.starts_with("jsonrpc error"))
}

/// Add one audit line to one day's buckets, by the page's rule.
///
/// The order is the page's: a channel boundary is not a call at all; a failed poll is its own bucket
/// and no failure count includes it; `caller: "client"` or a token proves a client; `caller:
/// "console"` is the console's own read; everything else is a real line whose caller was never
/// recorded. A failure is [`day_failed`]'s rule, the same one `/fleet` and the timeline use.
fn add_to_day(day: &mut DayBuckets, line: &Value) {
    if is_channel_boundary(line) {
        return;
    }
    let failed = day_failed(line);
    if line.get("kind").and_then(Value::as_str) == Some("poll") {
        day.poll += 1;
        day.poll_failed += u64::from(failed);
    } else if is_client_call(line) {
        day.client_calls += 1;
        day.failed += u64::from(failed);
    } else if line.get("caller").and_then(Value::as_str) == Some("console") {
        day.console += 1;
        day.console_failed += u64::from(failed);
    } else {
        day.unattributed += 1;
        day.unattributed_failed += u64::from(failed);
    }
}

#[cfg(test)]
mod shared_table {
    use super::*;
    use serde_json::Value;

    /// The table, read from the repo's specs — the same file the page's test reads.
    fn table() -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/superpowers/specs/audit-buckets.json");
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|cause| panic!("the shared table at {}: {cause}", path.display()));
        serde_json::from_str(&text).expect("the shared table is JSON")
    }

    fn is_poll(line: &Value) -> bool {
        line.get("kind").and_then(Value::as_str) == Some("poll")
    }

    fn is_console_read(line: &Value) -> bool {
        !is_channel_boundary(line)
            && !is_poll(line)
            && line.get("caller").and_then(Value::as_str) == Some("console")
    }

    #[test]
    fn the_bucketing_rule_is_the_shared_table() {
        let table = table();
        let cases = table["cases"].as_array().expect("the table holds cases");
        assert!(!cases.is_empty(), "a table with no cases proves nothing");
        for case in cases {
            let why = case["why"].as_str().unwrap_or("(no reason given)");
            let line = &case["line"];
            assert_eq!(
                is_channel_boundary(line),
                case["boundary"].as_bool().unwrap(),
                "{why}: boundary"
            );
            assert_eq!(
                is_poll(line),
                case["poll"].as_bool().unwrap(),
                "{why}: poll"
            );
            assert_eq!(
                is_client_call(line),
                case["client"].as_bool().unwrap(),
                "{why}: client"
            );
            assert_eq!(
                is_console_read(line),
                case["console"].as_bool().unwrap(),
                "{why}: console"
            );
        }
    }

    #[test]
    fn every_case_but_a_boundary_lands_in_at_most_one_bucket() {
        // The four buckets are the page's day line and they PARTITION the work. A line in two of them
        // is a sentence that states one number twice; a line in none is a row the page draws and the
        // header does not count — which is what "unattributed" is for.
        let table = table();
        let cases = table["cases"].as_array().expect("cases");
        let mut unattributed = 0;
        for case in cases {
            let line = &case["line"];
            if is_channel_boundary(line) {
                assert!(
                    !is_poll(line) && !is_client_call(line) && !is_console_read(line),
                    "a boundary is in no bucket: {}",
                    case["why"]
                );
                continue;
            }
            let count = usize::from(is_poll(line))
                + usize::from(is_client_call(line))
                + usize::from(is_console_read(line));
            assert!(
                count <= 1,
                "a line is in at most one bucket: {}",
                case["why"]
            );
            if count == 0 {
                unattributed += 1;
            }
        }
        assert!(
            unattributed > 0,
            "the table must hold a case that lands in no bucket, or the fourth one is untested"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICE: &str = "abababababababababababababababababababababababababababababababab";

    /// One boundary line, exactly as the channel registry writes it.
    fn boundary(device: &str, event: &str, ts_ms: u64) -> Value {
        serde_json::json!({
            "ts_ms": ts_ms,
            "kind": "device",
            "device_id": device,
            "status": 200,
            "tool": event,
            "caller": "console",
        })
    }

    /// A directory this test owns, removed with it.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "summrise-audit-unit-{}-{label}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the test directory is creatable");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Write lines oldest first, as the writer appends them.
    fn write_audit(dir: &Path, lines: &[Value]) {
        let record = summrise_record::Record::open_file(dir.join("audit.db"), u64::MAX)
            .expect("the audit record opens");
        for line in lines {
            let ts_ms = line["ts_ms"].as_u64().unwrap_or(0) as i64;
            record
                .append(ts_ms, line.to_string())
                .expect("the line is recorded");
        }
    }

    #[tokio::test]
    async fn an_old_jsonl_index_is_imported_once() {
        let dir = TempDir::new("audit-import");
        std::fs::write(
            dir.0.join("audit.1.jsonl"),
            format!(
                "{}\n",
                serde_json::json!({ "ts_ms": 1, "kind": "register" })
            ),
        )
        .expect("the old generation writes");
        std::fs::write(
            dir.0.join("audit.jsonl"),
            format!("{}\n", serde_json::json!({ "ts_ms": 2, "kind": "auth" })),
        )
        .expect("the old file writes");

        let audit = Audit::new(&dir.0, u64::MAX);
        let lines = audit.newest(10).await;
        assert_eq!(lines.len(), 2, "both old lines were imported: {lines:?}");
        assert_eq!(lines[0]["kind"], serde_json::json!("auth"));
        assert_eq!(lines[1]["kind"], serde_json::json!("register"));
        assert_eq!(audit.source().await.file.as_deref(), Some("audit.db"));

        let again = Audit::new(&dir.0, u64::MAX);
        assert_eq!(
            again.newest(10).await.len(),
            2,
            "a second open does not import again"
        );
    }

    /// A proxied call's line names the `trace.call` that joins it to the device journal's pair; an
    /// operator action proxied nothing, so its line has no trace at all — not a null one.
    #[tokio::test]
    async fn a_proxied_call_line_carries_its_trace_and_an_operator_action_has_none() {
        let dir = TempDir::new("trace-join");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        for (kind, tool, trace) in [
            ("mcp", Some("host.facts"), Some("console-abc-1")),
            ("grant", None, None),
        ] {
            assert!(
                audit
                    .append(&Entry {
                        ts_ms: 7,
                        kind,
                        device_id: None,
                        status: 200,
                        detail: None,
                        tool,
                        token_id: None,
                        caller: None,
                        trace,
                        txn: None,
                        machine_seq: None,
                        actor: None,
                    })
                    .await
            );
        }
        let lines = audit.newest(2).await;
        assert_eq!(lines[1]["trace"], serde_json::json!("console-abc-1"));
        assert!(
            lines[0].get("trace").is_none(),
            "an operator action writes no trace field: {}",
            lines[0]
        );
    }

    /// The page's snapshot seam is synchronous; its read must agree with `/audit`'s about the
    /// index, including the one rotated generation.
    #[tokio::test]
    async fn the_blocking_snapshot_read_matches_the_async_read() {
        let dir = TempDir::new("snapshot-blocking");
        write_audit(
            &dir.0,
            &[
                serde_json::json!({ "ts_ms": 3, "kind": "grant" }),
                serde_json::json!({ "ts_ms": 4, "kind": "grant" }),
            ],
        );
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        write_audit(
            &dir.0,
            &[serde_json::json!({ "ts_ms": 1, "kind": "register" })],
        );

        for limit in [0usize, 1, 2, 3, 10] {
            assert_eq!(
                audit.newest(limit).await,
                audit.newest_blocking(limit),
                "limit {limit}"
            );
        }
    }

    /// The page keeps the newest device events so a reconnect can be handed what it missed.
    #[test]
    fn buffered_device_events_replay_after_a_cursor() {
        let dir = TempDir::new("replay");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        for (device, seq) in [("a", 1u64), ("a", 2), ("b", 1)] {
            audit.publish(serde_json::json!({
                "device_event": { "device": device, "event": { "seq": seq } }
            }));
        }
        let replayed = audit.events_after("a", 1);
        assert_eq!(replayed.len(), 1);
        assert_eq!(replayed[0]["device_event"]["event"]["seq"], 2);
        assert!(audit.events_after("a", 2).is_empty());
        assert_eq!(audit.events_after("b", 0).len(), 1);

        // A clone is the same index: the page and the console's control role share one stream.
        let other = audit.clone();
        assert_eq!(other.events_after("b", 0).len(), 1);
    }

    #[test]
    fn an_audit_cursor_is_served_only_to_the_device_owner() {
        use crate::workspace::{Workspace, WS_AUDIT_DENIED};
        let a = Workspace::fixture(1);
        let b = Workspace::fixture(2);
        let dir = TempDir::new("owner");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        audit.admit_for(DEVICE, &a.id);
        audit.publish(serde_json::json!({
            "device_event": { "device": DEVICE, "event": { "seq": 1 } }
        }));

        // B gets only the denial code: no event bytes cross the workspace boundary.
        assert_eq!(
            audit.events_after_for(DEVICE, 0, &b.id),
            Err(AuditDenied::WorkspaceDenied(WS_AUDIT_DENIED))
        );
        assert_eq!(audit.events_after_for(DEVICE, 0, &a.id).unwrap().len(), 1);
        // The legacy local cursor cannot reach a device admitted to another workspace: it fails
        // closed rather than serving A's events to a caller whose namespace does not own them.
        // The unchanged `buffered_device_events_replay_after_a_cursor` test pins the legacy path.
        assert!(audit.events_after(DEVICE, 0).is_empty());

        // A device with no recorded owner is adopted into the caller's workspace once, rather
        // than silently hidden from every caller (the in-memory form of the load-time rule).
        let unowned = TempDir::new("unowned");
        let other = Audit::new(&unowned.0, AUDIT_MAX_BYTES);
        other.publish(serde_json::json!({
            "device_event": { "device": DEVICE, "event": { "seq": 3 } }
        }));
        let adopted = other
            .events_after_for(DEVICE, 0, &b.id)
            .expect("legacy adoption");
        assert_eq!(adopted.len(), 1);
        assert_eq!(
            other.events_after_for(DEVICE, 0, &a.id),
            Err(AuditDenied::WorkspaceDenied(WS_AUDIT_DENIED)),
            "once adopted into B, A cannot read it"
        );
    }

    #[test]
    fn a_left_and_the_joined_after_it_are_one_absence() {
        let lines = vec![
            boundary(DEVICE, DEVICE_JOINED, 1_000),
            boundary(DEVICE, DEVICE_LEFT, 400),
        ];
        assert_eq!(
            outages_from(&lines).get(DEVICE),
            Some(&Absence {
                away_ms: 600,
                back_at_ms: 1_000,
                source: "console",
            })
        );
    }

    #[test]
    fn a_left_with_no_joined_is_still_away_and_proves_nothing() {
        let lines = vec![boundary(DEVICE, DEVICE_LEFT, 400)];
        assert!(outages_from(&lines).is_empty());
    }

    #[test]
    fn the_silence_start_is_the_newest_left_that_no_join_closed() {
        // A window with no boundary proves no silence.
        assert!(open_lefts_from(&[]).is_empty());
        // The newest close still open is the start `/fleet` uses as `last_left_ms`.
        assert_eq!(
            open_lefts_from(&[boundary(DEVICE, DEVICE_LEFT, 400)]).get(DEVICE),
            Some(&400)
        );
        // A join after the close ended that silence, so the close is not the current one.
        assert!(open_lefts_from(&[
            boundary(DEVICE, DEVICE_JOINED, 500),
            boundary(DEVICE, DEVICE_LEFT, 400),
        ])
        .is_empty());
        // Two open closes: the newest is the one a page ages.
        assert_eq!(
            open_lefts_from(&[
                boundary(DEVICE, DEVICE_LEFT, 400),
                boundary(DEVICE, DEVICE_LEFT, 100),
            ])
            .get(DEVICE),
            Some(&400)
        );
        // A close with a join, then another close: only the last one is still open.
        assert_eq!(
            open_lefts_from(&[
                boundary(DEVICE, DEVICE_LEFT, 900),
                boundary(DEVICE, DEVICE_JOINED, 800),
                boundary(DEVICE, DEVICE_LEFT, 400),
            ])
            .get(DEVICE),
            Some(&900)
        );
    }

    #[test]
    fn a_join_that_replaced_a_live_channel_is_not_an_absence() {
        // Two joins and no left between: the device was up the whole time.
        let lines = vec![
            boundary(DEVICE, DEVICE_JOINED, 2_000),
            boundary(DEVICE, DEVICE_JOINED, 1_000),
        ];
        assert!(outages_from(&lines).is_empty());
    }

    #[test]
    fn the_newest_completed_pair_is_the_one_reported() {
        let lines = vec![
            boundary(DEVICE, DEVICE_JOINED, 3_000),
            boundary(DEVICE, DEVICE_LEFT, 2_000),
            boundary(DEVICE, DEVICE_JOINED, 1_000),
            boundary(DEVICE, DEVICE_LEFT, 500),
        ];
        assert_eq!(
            outages_from(&lines).get(DEVICE),
            Some(&Absence {
                away_ms: 1_000,
                back_at_ms: 3_000,
                source: "console",
            })
        );
    }

    #[test]
    fn a_left_written_after_the_join_it_precedes_still_pairs() {
        // The close's append and the reopen's race the writer; the timestamps are the ordering, so a
        // joined line above the left it followed is still one absence.
        let lines = vec![
            boundary(DEVICE, DEVICE_JOINED, 1_000),
            boundary(DEVICE, DEVICE_LEFT, 400),
        ];
        assert_eq!(
            outages_from(&lines).get(DEVICE),
            Some(&Absence {
                away_ms: 600,
                back_at_ms: 1_000,
                source: "console",
            })
        );
    }

    #[test]
    fn two_devices_do_not_borrow_each_others_boundaries() {
        let other = "cd".repeat(32);
        let lines = vec![
            boundary(DEVICE, DEVICE_JOINED, 900),
            boundary(&other, DEVICE_JOINED, 500),
            boundary(&other, DEVICE_LEFT, 400),
        ];
        let absences = outages_from(&lines);
        assert_eq!(
            absences.get(&other),
            Some(&Absence {
                away_ms: 100,
                back_at_ms: 500,
                source: "console",
            })
        );
        assert_eq!(
            absences.get(DEVICE),
            None,
            "this device has no left in the window"
        );
    }

    #[test]
    fn the_window_counts_each_devices_joins_and_leaves() {
        // The counted lines are the same `device.joined` / `device.left` rows the outages are
        // derived from: a retry that was accepted is a join even when no left was written, so the
        // tally is the console's own record of its attempts.
        let other = "cd".repeat(32);
        let lines = vec![
            boundary(DEVICE, DEVICE_LEFT, 900),
            boundary(&other, DEVICE_JOINED, 800),
            boundary(DEVICE, DEVICE_JOINED, 700),
            boundary(DEVICE, DEVICE_JOINED, 600),
            boundary(DEVICE, DEVICE_LEFT, 500),
            boundary(DEVICE, DEVICE_JOINED, 400),
            serde_json::json!({
                "ts_ms": 300,
                "kind": "mcp",
                "device_id": DEVICE,
                "tool": "runs.exec",
                "status": 200,
            }),
        ];

        let activity = activity_from(&lines);
        assert_eq!(
            activity.get(DEVICE),
            Some(&ChannelActivity { joined: 3, left: 2 })
        );
        assert_eq!(
            activity.get(&other),
            Some(&ChannelActivity { joined: 1, left: 0 })
        );
        assert_eq!(
            activity.len(),
            2,
            "a call is not a channel boundary: {activity:?}"
        );
    }

    #[test]
    fn the_window_reports_the_lines_it_read_and_the_moments_they_span() {
        // The window's count is its own length, never the `FLEET_WINDOW` cap: a short file was
        // being called 2,000 lines beside a 1,000-line trace (task 76). The span is the distance
        // between the newest and oldest moments of the same lines, so the tally can be read as a
        // rate.
        let lines = vec![
            boundary(DEVICE, DEVICE_JOINED, 10_000),
            serde_json::json!({
                "ts_ms": 6_000,
                "kind": "mcp",
                "device_id": DEVICE,
                "status": 200,
            }),
            boundary(DEVICE, DEVICE_LEFT, 2_000),
        ];
        assert_eq!(
            WindowFacts::of(&lines),
            WindowFacts {
                lines: 3,
                span_ms: Some(8_000),
            },
            "the count is the window's length and the span its oldest-to-newest distance"
        );
    }

    #[test]
    fn a_window_whose_ends_carry_no_moment_has_no_span() {
        // A line without `ts_ms` (written before the field, or synthetic) cannot date the window.
        // The count stands; the span is absent rather than invented.
        let lines = vec![
            boundary(DEVICE, DEVICE_JOINED, 10_000),
            serde_json::json!({
                "kind": "mcp",
                "device_id": DEVICE,
                "status": 200,
            }),
        ];
        assert_eq!(
            WindowFacts::of(&lines),
            WindowFacts {
                lines: 2,
                span_ms: None,
            },
            "one undated end is not a duration"
        );
    }

    #[tokio::test]
    async fn only_the_newest_window_of_lines_is_consulted() {
        let dir = TempDir::new("window");
        let mut lines = vec![
            boundary(DEVICE, DEVICE_LEFT, 100),
            boundary(DEVICE, DEVICE_JOINED, 200),
        ];
        // Push the pair behind the window: a newer line for another device is still a line.
        for index in 0..FLEET_WINDOW {
            lines.push(serde_json::json!({
                "ts_ms": 1_000 + index as u64,
                "kind": "mcp",
                "device_id": "cd".repeat(32),
                "status": 200,
                "tool": "files.read",
            }));
        }
        write_audit(&dir.0, &lines);
        let audit = Audit::new(&dir.0, u64::MAX);
        assert!(
            audit
                .fleet_window()
                .await
                .boundaries
                .last_outages
                .is_empty(),
            "a pair older than the newest {FLEET_WINDOW} lines is not read"
        );
        assert!(
            audit.fleet_window().await.boundaries.last_lefts.is_empty(),
            "a close older than the newest {FLEET_WINDOW} lines is not read either"
        );
        let capped = audit.fleet_window().await;
        assert_eq!(
            capped.read.lines, FLEET_WINDOW,
            "a file longer than the cap reports the lines the read returned"
        );
        assert_eq!(
            capped.read.span_ms,
            Some(1_999),
            "the read's 2,000 newest lines run from 1,000 to 2,999 ms"
        );

        // Leave the pair exactly inside the window: 2 boundary lines and 1,998 fillers are 2,000.
        write_audit(&dir.0, &lines[..FLEET_WINDOW]);
        assert_eq!(
            audit
                .fleet_window()
                .await
                .boundaries
                .last_outages
                .get(DEVICE),
            Some(&Absence {
                away_ms: 100,
                back_at_ms: 200,
                source: "console",
            })
        );
    }

    /// One proxied call, with the two proofs of a client and the failure left to the test.
    fn call(
        device: &str,
        ts_ms: u64,
        caller: Option<&str>,
        token: Option<&str>,
        status: u16,
    ) -> Value {
        let mut line = serde_json::json!({
            "ts_ms": ts_ms,
            "kind": "mcp",
            "device_id": device,
            "status": status,
            "tool": "files.read",
        });
        if let Some(caller) = caller {
            line["caller"] = serde_json::json!(caller);
        }
        if let Some(token) = token {
            line["token_id"] = serde_json::json!(token);
        }
        line
    }

    #[test]
    fn the_days_buckets_count_the_ais_calls_and_only_their_failures() {
        let token = "ab".repeat(32);
        let lines = vec![
            // A caller of `client` is a client's call whether or not a token authenticated it.
            call(DEVICE, 900, Some("client"), None, 200),
            // No caller is not proof of the console: a token is proof of a client. This one
            // failed at the tool level, carried inside an HTTP 200.
            {
                let mut line = call(DEVICE, 800, None, Some(&token), 200);
                line["detail"] = serde_json::json!("jsonrpc error -32000");
                line
            },
            // The console's own read is never the AI's work, even if a token appeared on it.
            call(DEVICE, 700, Some("console"), Some(&token), 500),
            // A failed poll is the console retrying itself: not a call, and no failure of the AI's.
            {
                let mut line = call(DEVICE, 600, Some("console"), None, 502);
                line["kind"] = serde_json::json!("poll");
                line
            },
            // A channel boundary names the machine but is a fact about its channel, not its work.
            boundary(DEVICE, DEVICE_LEFT, 500),
            // Neither a caller nor a token: unattributed, and it belongs to no count of the AI's.
            call(DEVICE, 400, None, None, 200),
            // A 424 is a tool-level failure the console stored as a refusal.
            call(DEVICE, 300, Some("client"), None, 424),
            // The live stream's explicit `ok: false` fails at 200; a stored line has no `ok`, but
            // the two shapes must count the same way.
            {
                let mut line = call(DEVICE, 200, Some("client"), None, 200);
                line["ok"] = serde_json::json!(false);
                line
            },
        ];

        let mut day = DayBuckets::default();
        for line in &lines {
            add_to_day(&mut day, line);
        }
        assert_eq!(
            day,
            DayBuckets {
                client_calls: 4,
                failed: 3,
                console: 1,
                console_failed: 1,
                poll: 1,
                poll_failed: 1,
                unattributed: 1,
                unattributed_failed: 0,
            }
        );
    }

    #[tokio::test]
    async fn a_machines_day_is_a_zero_only_when_the_day_holds_a_line_for_it() {
        let dir = TempDir::new("day-presence");
        let other = "cd".repeat(32);
        let start = day_start(NOW_MS);
        write_audit(
            &dir.0,
            &[call(&other, start + 1_000, Some("console"), None, 200)],
        );
        let day = Audit::new(&dir.0, u64::MAX).day(NOW_MS).await;

        assert_eq!(
            day.devices.get(&other).map(|day| day.client_calls),
            Some(0),
            "a machine with only console reads has a day of zero calls, not an omitted one"
        );
        assert!(
            !day.devices.contains_key(DEVICE),
            "a machine the day never names has no day to serve"
        );
    }

    /// One local calendar day, whatever the console host's zone: the tests compute the boundary
    /// with the same function the read uses, so a machine in UTC and a machine in +08 both pass.
    fn day_start(now_ms: u64) -> u64 {
        local_day_start_ms(now_ms)
    }

    /// 2026-11-05 16:30 UTC, an instant far enough from both midnights that a test's offsets stay
    /// inside one local day.
    const NOW_MS: u64 = 1_793_000_000_000;

    #[tokio::test]
    async fn the_day_is_the_whole_day_not_the_newest_window() {
        let dir = TempDir::new("day-vs-window");
        let other = "cd".repeat(32);
        let start = day_start(NOW_MS);
        let at = |seconds: u64| start + seconds * 1_000;
        // Ten client calls at the day's start.
        let mut lines: Vec<Value> = (0..10)
            .map(|index| call(DEVICE, at(10 + index), Some("client"), None, 200))
            .collect();
        // Then another machine's 1,997 newer calls. The fleet's 2,000-line window drops the seven
        // oldest of this machine's day; the day read still starts at midnight.
        for index in 0..1_997 {
            lines.push(call(&other, at(100 + index), Some("client"), None, 200));
        }
        write_audit(&dir.0, &lines);
        let audit = Audit::new(&dir.0, u64::MAX);

        let day = audit.day(NOW_MS).await;
        assert_eq!(
            day.devices.get(DEVICE),
            Some(&DayBuckets {
                client_calls: 10,
                ..DayBuckets::default()
            }),
            "the day read starts at midnight, so all ten calls are today"
        );
        assert_eq!(
            day.lines_read, 2_007,
            "the scan reads the whole day once, not the fleet's window"
        );

        // The window read still holds only the newest three of the same day; the day read above
        // is the one `/fleet` now serves, and the two numbers are allowed to differ.
        let window = audit.newest(FLEET_WINDOW).await;
        let window_calls = window
            .iter()
            .filter(|line| {
                line.get("device_id").and_then(Value::as_str) == Some(DEVICE)
                    && is_client_call(line)
            })
            .count();
        assert_eq!(window_calls, 3, "the window holds only the newest three");
    }

    #[tokio::test]
    async fn the_day_count_cannot_shrink_as_the_window_slides() {
        let dir = TempDir::new("day-monotonic");
        let other = "cd".repeat(32);
        let start = day_start(NOW_MS);
        let at = |seconds: u64| start + seconds * 1_000;
        let lines: Vec<Value> = (0..10)
            .map(|index| call(DEVICE, at(10 + index), Some("client"), None, 200))
            .collect();
        write_audit(&dir.0, &lines);
        let audit = Audit::new(&dir.0, u64::MAX);
        let first = audit.day(NOW_MS).await;
        assert_eq!(
            first.devices.get(DEVICE).map(|day| day.client_calls),
            Some(10)
        );

        // The day goes on: another machine writes past the fleet's window. The day count may only
        // grow; only a rotation can take today's earlier lines out of the current file.
        let mut later: Vec<Value> = Vec::new();
        for index in 0..3_000 {
            later.push(call(&other, at(1_000 + index), Some("client"), None, 200));
        }
        write_audit(&dir.0, &later);
        let second = audit.day(NOW_MS).await;
        assert_eq!(
            second.devices.get(DEVICE).map(|day| day.client_calls),
            Some(10),
            "the sliding window does not shorten the day"
        );
        assert!(
            second.devices[DEVICE].client_calls >= first.devices[DEVICE].client_calls,
            "a day read may not decrease while the day is still running"
        );
    }

    #[tokio::test]
    async fn a_day_that_reaches_midnight_is_whole_and_says_nothing_about_a_start() {
        let dir = TempDir::new("day-full");
        let start = day_start(NOW_MS);
        // One line before midnight; the scan stops at it and does not count it.
        let lines = vec![
            call(DEVICE, start - 1_000, Some("client"), None, 200),
            call(DEVICE, start, Some("client"), None, 200),
            call(DEVICE, start + 60_000, Some("client"), None, 424),
        ];
        write_audit(&dir.0, &lines);
        let audit = Audit::new(&dir.0, u64::MAX);

        let day = audit.day(NOW_MS).await;
        assert_eq!(
            day.since_ms, None,
            "midnight is in the file: the day is whole"
        );
        assert!(!day.bounded);
        assert_eq!(
            day.devices.get(DEVICE),
            Some(&DayBuckets {
                client_calls: 2,
                failed: 1,
                ..DayBuckets::default()
            })
        );
        assert_eq!(
            day.lines_read, 3,
            "the line that proves midnight is read, then the scan stops"
        );
    }

    #[tokio::test]
    async fn a_file_that_starts_after_midnight_says_since_its_oldest_line() {
        let dir = TempDir::new("day-rotation");
        let start = day_start(NOW_MS);
        // 03:12, the shape a rotation leaves: the day's earlier lines are in audit.1.jsonl and the
        // current file cannot count them.
        let since = start + (3 * 60 + 12) * 60_000;
        let lines = vec![
            call(DEVICE, since, Some("client"), None, 200),
            call(DEVICE, since + 60_000, Some("client"), None, 500),
        ];
        write_audit(&dir.0, &lines);
        let audit = Audit::new(&dir.0, u64::MAX);

        let day = audit.day(NOW_MS).await;
        assert_eq!(day.since_ms, Some(since), "the sentence says since 03:12");
        assert!(!day.bounded);
        assert_eq!(
            day.devices.get(DEVICE),
            Some(&DayBuckets {
                client_calls: 2,
                failed: 1,
                ..DayBuckets::default()
            })
        );
        assert_eq!(day.lines_read, 2);
    }

    #[tokio::test]
    async fn a_range_is_half_open_and_ignores_lines_outside_it() {
        let dir = TempDir::new("range-half-open");
        write_audit(
            &dir.0,
            &[
                call(DEVICE, 500, Some("client"), None, 200),
                call(DEVICE, 1_000, Some("client"), None, 200),
                call(DEVICE, 1_999, Some("client"), None, 200),
                call(DEVICE, 2_000, Some("client"), None, 200),
            ],
        );
        let audit = Audit::new(&dir.0, u64::MAX);

        let read = audit.range(1_000, 2_000).await;
        let times: Vec<u64> = read
            .lines
            .iter()
            .filter_map(|line| line["ts_ms"].as_u64())
            .collect();
        assert_eq!(
            times,
            vec![1_999, 1_000],
            "`from` belongs and `to` does not, newest first"
        );
        assert!(!read.bounded);
        assert_eq!(
            read.lines_read, 4,
            "the scan counts the line that proves the cut"
        );
        assert_eq!(read.since_ms, None, "the 500 proves the range's start");

        let read = audit.range(0, 3_000).await;
        let times: Vec<u64> = read
            .lines
            .iter()
            .filter_map(|line| line["ts_ms"].as_u64())
            .collect();
        assert_eq!(times, vec![2_000, 1_999, 1_000, 500]);
        assert_eq!(
            read.since_ms,
            Some(500),
            "coverage starts at the record's oldest line"
        );
    }

    #[tokio::test]
    async fn a_range_the_bound_cut_says_where_its_coverage_starts() {
        let dir = TempDir::new("range-bound-unit");
        let lines: Vec<Value> = (1..=5)
            .map(|second| call(DEVICE, second * 1_000, Some("client"), None, 200))
            .collect();
        write_audit(&dir.0, &lines);
        let audit = Audit::new(&dir.0, u64::MAX);

        let read = audit.range_with_limit(1_000, 100_000, 2).await;
        let times: Vec<u64> = read
            .lines
            .iter()
            .filter_map(|line| line["ts_ms"].as_u64())
            .collect();
        assert_eq!(times, vec![5_000, 4_000]);
        assert!(read.bounded, "the injected bound stopped the scan");
        assert_eq!(read.lines_read, 2);
        assert_eq!(
            read.since_ms,
            Some(4_000),
            "the count covers the lines the bound let the scan read"
        );
    }

    #[tokio::test]
    async fn the_scan_says_when_its_line_bound_stopped_it() {
        let dir = TempDir::new("day-bound");
        let start = day_start(NOW_MS);
        let lines: Vec<Value> = (0..5)
            .map(|index| {
                call(
                    DEVICE,
                    start + (index + 1) * 1_000,
                    Some("client"),
                    None,
                    200,
                )
            })
            .collect();
        write_audit(&dir.0, &lines);
        let audit = Audit::new(&dir.0, u64::MAX);

        let day = audit.day_with_limit(NOW_MS, 2).await;
        assert!(day.bounded, "the bound was hit before midnight");
        assert_eq!(day.lines_read, 2);
        assert_eq!(
            day.since_ms,
            Some(start + 4_000),
            "the count covers since the oldest line it read"
        );
        assert_eq!(
            day.devices.get(DEVICE).map(|day| day.client_calls),
            Some(2),
            "a bounded read reports the lines it counted, not a guess at the rest"
        );
    }
}

#[cfg(test)]
mod ops_tests {
    use super::*;

    /// A directory this module owns; the legacy `tests` module's helper is private to it.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("summrise-ops-unit-{}-{label}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the test directory is creatable");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn row(seq: u64) -> Value {
        serde_json::json!({ "device_event": { "device": "d", "event": { "seq": seq } } })
    }

    #[test]
    fn eviction_emits_a_gap_and_resume_reports_the_missing_span() {
        let mut buffer = OpsReplayBuffer::new(4);
        for seq in 1..=4 {
            assert!(
                buffer.push(&row(seq)).is_empty(),
                "no eviction below the cap"
            );
        }
        assert_eq!(buffer.len(), 4);
        assert_eq!(buffer.push(&row(5)).len(), 1, "the cap+1 row evicts seq 1");
        assert_eq!(buffer.push(&row(6)).len(), 1, "the next row evicts seq 2");
        // A cursor at seq 0 still needs the evicted span 1..2; at seq 2 nothing after the cursor
        // was lost, so no gap would be owed.
        let cursor = LastEventId::parse("device:d:0").expect("the legacy cursor parses");
        let replay = buffer.resume(Some(&cursor), None);
        let events: Vec<u64> = replay
            .events
            .iter()
            .map(|row| row["device_event"]["event"]["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(events, vec![3, 4, 5, 6]);
        assert_eq!(replay.gaps.len(), 1);
        let gap = &replay.gaps[0];
        assert_eq!((gap.from, gap.to, gap.count), (1, 2, 2));
        assert_eq!(gap.reason, GapReason::BroadcastLag);
        assert_eq!(gap.source, "device_journal");
        assert!(gap
            .reread
            .as_deref()
            .is_some_and(|url| url.contains("/ops/query?after=")));
        assert_eq!(replay.newest.as_deref(), Some("ops:device_journal:-:-:d:6"));
    }

    #[test]
    fn cap_boundaries_are_exact_at_256_and_512() {
        for cap in [OPS_SUBSCRIBER_CAPACITY, OPS_REPLAY_CAPACITY] {
            let mut buffer = OpsReplayBuffer::new(cap);
            for seq in 1..=cap as u64 {
                assert!(buffer.push(&row(seq)).is_empty(), "cap {cap}, seq {seq}");
            }
            assert_eq!(buffer.len(), cap);
            let frames = buffer.push(&row(cap as u64 + 1));
            assert_eq!(
                frames.len(),
                1,
                "one eviction, one explicit gap at cap {cap}"
            );
            match &frames[0] {
                OpsFrame::Gap(gap) => {
                    assert_eq!((gap.from, gap.to, gap.count), (1, 1, 1));
                    assert_eq!(gap.reason, GapReason::BroadcastLag);
                }
                OpsFrame::Event(_) => panic!("an eviction is not an event"),
            }
            assert_eq!(buffer.len(), cap, "the ring never grows past its cap");
        }
        assert_eq!(OPS_SUBSCRIBER_CAPACITY, 256);
        assert_eq!(OPS_REPLAY_CAPACITY, 512);
    }

    #[test]
    fn a_boot_change_restarts_from_newest_with_an_explicit_gap() {
        let mut buffer = OpsReplayBuffer::new(4);
        for seq in 1..=3 {
            buffer.push(&serde_json::json!({
                "source": "device_journal", "boot": "b1", "seq": seq, "device_id": "d"
            }));
        }
        let cursor = LastEventId::parse("ops:device_journal:-:b0:d:2").expect("the cursor parses");
        let replay = buffer.resume(Some(&cursor), None);
        assert_eq!(replay.gaps.len(), 1);
        assert_eq!(replay.gaps[0].reason, GapReason::JournalReset);
        assert_eq!(replay.gaps[0].from, 0);
        assert_eq!(replay.gaps[0].to, 1);
        assert_eq!(replay.events.len(), 3, "a reset serves the newest snapshot");

        let frames = buffer.push(&serde_json::json!({
            "source": "device_journal", "boot": "b2", "seq": 1, "device_id": "d"
        }));
        assert!(matches!(&frames[0], OpsFrame::Gap(gap) if gap.reason == GapReason::JournalReset));
    }

    #[test]
    fn cursor_headers_parse_and_a_bad_one_is_reported() {
        let id = LastEventId {
            source: "device_journal".to_owned(),
            epoch: Some("e1".to_owned()),
            boot: Some("b1".to_owned()),
            device: Some("d".to_owned()),
            seq: 9,
        };
        let header = id.to_header();
        assert_eq!(header, "ops:device_journal:e1:b1:d:9");
        assert_eq!(LastEventId::parse(&header), Some(id));
        assert_eq!(
            LastEventId::parse("device:d:3"),
            Some(LastEventId {
                source: "device_journal".to_owned(),
                device: Some("d".to_owned()),
                seq: 3,
                ..Default::default()
            })
        );
        assert_eq!(LastEventId::parse("device:d"), None);
        assert_eq!(LastEventId::parse("ops:device_journal:-:b1:d:bad"), None);
        assert_eq!(
            LastEventId::parse("ops:device_journal:-:b1:9"),
            None,
            "the device is part of the cursor"
        );

        let dir = TempDir::new("cursor-bad");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        let replay = audit.ops_resume(Some("not-a-cursor"));
        assert!(replay.rejected_cursor);
        assert!(
            replay.events.is_empty(),
            "a bad cursor serves no silent snapshot"
        );
    }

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

    #[test]
    fn the_legacy_publish_path_keeps_its_shape_and_silent_window() {
        let dir = TempDir::new("ops-legacy");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        let mut receiver = audit.follow();
        let legacy = serde_json::json!({
            "device_event": { "device": "a", "event": { "seq": 1 } }, "sentence": "Legacy"
        });
        audit.publish(legacy.clone());
        assert_eq!(receiver.try_recv().expect("the legacy frame"), legacy);
        assert!(
            receiver.try_recv().is_err(),
            "the legacy path emits no gap frame"
        );
        assert_eq!(audit.events_after("a", 0).len(), 1);
        assert_eq!(LIVE_AUDIT_CAPACITY, 256);
        assert_eq!(DEVICE_EVENT_REPLAY_CAPACITY, 512);

        // The Ops door reuses the legacy stream for the row itself, so old consumers still see it.
        let ops_row = row(1);
        assert!(audit.ops_publish(&ops_row).is_empty());
        assert_eq!(audit.events_after("a", 0).len(), 1, "different device");
        assert_eq!(
            audit.events_after("d", 0).len(),
            1,
            "the Ops row is on the legacy stream"
        );
    }

    #[test]
    fn ops_frames_never_reach_a_legacy_subscriber() {
        use tokio::sync::broadcast::error::TryRecvError;
        let dir = TempDir::new("ops-namespace");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        let mut legacy = audit.follow();
        let mut ops = audit.follow_ops();

        let gap = audit.ops_note(GapReason::RelayDown, "device_journal", Some("d"));
        let frame = ops.try_recv().expect("the Ops receiver sees the gap");
        assert_eq!(frame, serde_json::json!({ "gap": gap }));
        assert_eq!(
            legacy.try_recv(),
            Err(TryRecvError::Empty),
            "no gap on the legacy stream"
        );

        let ops_row = row(1);
        assert!(audit.ops_publish(&ops_row).is_empty());
        assert_eq!(
            legacy.try_recv().expect("the row still reaches legacy"),
            ops_row
        );
        assert_eq!(legacy.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(
            ops.try_recv().expect("the Ops event frame"),
            serde_json::json!({ "event": ops_row })
        );
        assert_eq!(ops.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn an_ops_subscriber_queue_overflows_at_256() {
        use tokio::sync::broadcast::error::TryRecvError;
        let dir = TempDir::new("ops-queue");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        let mut ops = audit.follow_ops();
        for seq in 1..=(OPS_SUBSCRIBER_CAPACITY + 1) as u64 {
            audit.ops_publish(&row(seq));
        }
        match ops.try_recv() {
            Err(TryRecvError::Lagged(lagged)) => assert_eq!(lagged, 1),
            other => panic!("the 257th frame must report one dropped frame: {other:?}"),
        }
    }

    #[test]
    fn a_canonical_cursor_is_device_scoped_and_keeps_device_in_reread() {
        let mut buffer = OpsReplayBuffer::new(8);
        for seq in 1..=4 {
            buffer.push(&row(seq)); // device d
        }
        for seq in 1..=4 {
            buffer.push(&serde_json::json!({
                "device_event": { "device": "other", "event": { "seq": seq } }
            }));
        }
        let cursor = LastEventId::parse("ops:device_journal:-:-:d:2").expect("device cursor");
        assert_eq!(cursor.device.as_deref(), Some("d"));
        let replay = buffer.resume(Some(&cursor), None);
        let devices: Vec<&str> = replay
            .events
            .iter()
            .map(|row| row["device_event"]["device"].as_str().unwrap())
            .collect();
        assert_eq!(
            devices,
            vec!["d", "d"],
            "a cursor without an explicit device is still scoped"
        );
        assert_eq!(replay.newest.as_deref(), Some("ops:device_journal:-:-:d:4"));
        let gap = buffer.note_gap(GapReason::BroadcastLag, "device_journal", Some("d"));
        assert!(gap.reread.unwrap().contains("device=d"));
    }

    #[test]
    fn coalescing_a_different_reason_keeps_range_count_and_prior_reason() {
        let mut buffer = OpsReplayBuffer::new(1);
        for seq in 1..=257 {
            buffer.push(&row(seq)); // 256 evictions = 256 remembered gaps
        }
        let gap = buffer.note_gap(GapReason::RelayDown, "device_journal", Some("d"));
        assert_eq!(gap.reason, GapReason::RelayDown);
        assert_eq!(gap.prior_reasons, vec![GapReason::BroadcastLag]);
        assert_eq!(
            gap.count, 1,
            "the folded gap's evicted row is still counted"
        );
        assert_eq!(gap.coalesced, 1);
        let value = serde_json::to_value(&gap).expect("the gap serialises");
        assert_eq!(value["reason"], serde_json::json!("relay_down"));
        assert!(value["prior_reasons"].is_array());
    }

    #[test]
    fn a_boot_change_does_not_inherit_the_old_boots_evictions() {
        let mut buffer = OpsReplayBuffer::new(2);
        for seq in 1..=4 {
            buffer.push(&serde_json::json!({
                "source": "device_journal", "boot": "b1", "seq": seq, "device_id": "d"
            }));
        }
        assert_eq!(buffer.evicted, 2);
        let frames = buffer.push(&serde_json::json!({
            "source": "device_journal", "boot": "b2", "seq": 1, "device_id": "d"
        }));
        match &frames[0] {
            OpsFrame::Gap(gap) => assert_eq!(
                gap.count, 2,
                "only the two rows retained in this boot were dropped by the reset"
            ),
            OpsFrame::Event(_) => panic!("a boot change is a gap, not an event"),
        }
        assert_eq!(buffer.evicted, 0);
        assert!(buffer.evicted_seqs.is_empty() && buffer.evicted_truncated == 0);
    }

    #[test]
    fn a_resume_far_behind_the_ring_counts_every_evicted_row() {
        let mut buffer = OpsReplayBuffer::new(4);
        for seq in 1..=300 {
            buffer.push(&row(seq));
        }
        assert_eq!(buffer.evicted, 296);
        assert_eq!(
            buffer.evicted_truncated, 40,
            "the seq window itself is bounded"
        );
        let replay = buffer.resume(Some(&LastEventId::parse("device:d:0").unwrap()), None);
        assert_eq!(
            replay.gaps[0].count, 296,
            "no eviction is silently undercounted"
        );
    }

    #[test]
    fn every_gap_reason_has_a_real_producer() {
        let dir = TempDir::new("gap-producers");
        let audit = Audit::new(&dir.0, AUDIT_MAX_BYTES);
        for reason in [GapReason::HeartbeatLost, GapReason::RelayDown] {
            let gap = audit.ops_note(reason, "device_journal", Some("d"));
            assert_eq!(gap.reason, reason);
            let value = serde_json::to_value(&gap).expect("the gap serialises");
            assert_eq!(value["reason"], serde_json::json!(reason.as_str()));
        }
    }
}
