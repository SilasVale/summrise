//! The namespaced `/ops/*` surface.
//!
//! This is a child module of [`crate::http`] (declared with a `#[path]` there so the console router
//! stays the single owner of route registration). Every route in the table below is registered once
//! by `Console::router` and its handler lives in exactly one sibling module. M0 registers the whole
//! table; later stages replace only their own module.
//!
//! Wire shapes match `ai-ops-backend-design.md` §2/§11 and the reviewed M0-T3 substrate: the
//! six-part cursor is `ops:<source>:<epoch|->:<boot|->:<device|->:<seq>`, a gap is
//! `{"gap":{from,to,count,reason,source,…}}`, and redaction is applied at publish (never at render)
//! with `ops:view:redacted` as the default. A cursor is always scoped to one device before it is
//! handed back, so a snapshot cannot send a viewer into another machine's stream.

use std::collections::VecDeque;
use std::sync::Mutex;

use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;
use serde_json::{json, Value};

use super::Operator;
use crate::config::OpsPolicy;

pub(crate) mod capability;
pub(crate) mod events;
pub(crate) mod frames;
pub(crate) mod frames_pack;
pub(crate) mod health;
pub(crate) mod heartbeat;
pub(crate) mod query;
pub(crate) mod replay;
pub(crate) mod takeover;

/// Per-subscriber queue cap. A full queue emits one `gap` and keeps the connection; it never grows
/// without bound and never reports lag as completeness (backend §2).
pub(crate) const OPS_SUBSCRIBER_CAPACITY: usize = 256;
/// Device-event replay window (the same number the legacy audit uses).
pub(crate) const OPS_REPLAY_CAPACITY: usize = 512;
/// Bounded gap history; older gaps are coalesced with a counted `coalesced` field.
pub(crate) const OPS_GAP_HISTORY_CAPACITY: usize = 256;
/// Default and ceiling for `GET /ops/query?limit=`.
pub(crate) const DEFAULT_QUERY_LIMIT: usize = 50;
pub(crate) const MAX_QUERY_LIMIT: usize = 200;
/// The rollout flag. `off` (the default) keeps today's SSE/polls byte-identical.
pub(crate) const OPS_FLAG: &str = "SUMMRISE_OPS_STREAM";

/// The one route table. Both registration and the dispatch test read this constant, so a route
/// cannot be registered without a test seeing it (or tested without being real).
// The manifest fields are the evidence and the dispatch test's contract; the router reads `path`
// at startup and the other fields are intentionally not needed to build an axum `MethodRouter`.
#[allow(dead_code)]
pub(crate) struct OpsRoute {
    pub(crate) path: &'static str,
    pub(crate) methods: &'static [&'static str],
    pub(crate) handler: &'static str,
    pub(crate) status: &'static str,
}

pub(crate) const OPS_ROUTES: &[OpsRoute] = &[
    OpsRoute {
        path: "/ops/query",
        methods: &["GET"],
        handler: "ops::query",
        status: "M0",
    },
    OpsRoute {
        path: "/ops/events",
        methods: &["GET"],
        handler: "ops::events",
        status: "M0",
    },
    OpsRoute {
        path: "/ops/capability",
        methods: &["POST"],
        handler: "ops::capability",
        status: "M0",
    },
    OpsRoute {
        path: "/ops/heartbeat",
        methods: &["POST"],
        handler: "ops::heartbeat",
        status: "M0",
    },
    OpsRoute {
        path: "/ops/frames",
        methods: &["GET"],
        handler: "ops::frames",
        status: "M1 stub",
    },
    OpsRoute {
        path: "/ops/replay",
        methods: &["GET"],
        handler: "ops::replay",
        status: "M2",
    },
    OpsRoute {
        path: "/ops/frames/pack",
        methods: &["GET"],
        handler: "ops::frames_pack",
        status: "M2",
    },
    OpsRoute {
        path: "/ops/health",
        methods: &["GET"],
        handler: "ops::health",
        status: "M0",
    },
    OpsRoute {
        path: "/ops/takeover",
        methods: &["POST"],
        handler: "ops::takeover",
        status: "O1-L2",
    },
];

/// Whether a path belongs to this namespace. The capability layer uses this before it reads a
/// header, so a legacy path takes exactly the same code path it did before the layer existed.
pub(crate) fn is_ops_path(path: &str) -> bool {
    path == "/ops" || path.starts_with("/ops/")
}

/// `SUMMRISE_OPS_STREAM`: absent, empty and unknown values all mean `off`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OpsMode {
    Off,
    Local,
    Relay,
}

impl OpsMode {
    pub(crate) fn parse(raw: Option<&str>) -> Self {
        // Literal match, like the device seam: a padded or upper-cased value is malformed and
        // must fail closed, never be normalised into a rollout stage.
        match raw.unwrap_or_default() {
            "local" => OpsMode::Local,
            "relay" => OpsMode::Relay,
            _ => OpsMode::Off,
        }
    }

    pub(crate) fn from_env() -> Self {
        // Reading a non-Unicode value is the same as not configuring the flag: never let a bad
        // environment turn on a new transport.
        Self::parse(std::env::var(OPS_FLAG).ok().as_deref())
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            OpsMode::Off => "off",
            OpsMode::Local => "local",
            OpsMode::Relay => "relay",
        }
    }

    /// At `off` there is no new transport. The route table still exists, so a UI can discover it,
    /// but only `/ops/health` answers facts; the rest say `ops_disabled` explicitly.
    pub(crate) fn streams_enabled(self) -> bool {
        !matches!(self, OpsMode::Off)
    }
}

/// The ops state the console owns: the rollout mode and one bounded event buffer shared by every
/// handler. Kept in `Inner` so a restart forgets it, just like sessions and captures.
pub(crate) struct OpsHub {
    pub(crate) mode: OpsMode,
    pub(crate) buffer: Mutex<OpsBuffer>,
}

impl OpsHub {
    pub(crate) fn new(mode: OpsMode) -> Self {
        Self {
            mode,
            buffer: Mutex::new(OpsBuffer::new()),
        }
    }
}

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

    fn same_stream(&self, other: &Cursor) -> bool {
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
    fn reread_for(source: &str, device: Option<&str>, seq: u64) -> String {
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

    fn broadcast_lag(source: &str, device: Option<&str>, from: u64, to: u64) -> Self {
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

/// The bounded replay/subscriber buffer. It is shared by every `/ops/*` handler through `Inner`.
#[derive(Debug)]
pub(crate) struct OpsBuffer {
    events: VecDeque<Value>,
    gaps: VecDeque<GapEvent>,
    dropped: usize,
    last_at_ms: Option<u64>,
}

impl Default for OpsBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl OpsBuffer {
    pub(crate) fn new() -> Self {
        Self {
            events: VecDeque::with_capacity(OPS_REPLAY_CAPACITY),
            gaps: VecDeque::with_capacity(OPS_GAP_HISTORY_CAPACITY),
            dropped: 0,
            last_at_ms: None,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.events.len()
    }

    // The M0 router and tests do not need these doors yet; M1's live subscriber uses `enqueue`,
    // source-reset reports use `push_gap`, and the health view uses `is_empty`.
    #[allow(dead_code)]
    pub(crate) fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub(crate) fn dropped(&self) -> usize {
        self.dropped
    }

    pub(crate) fn last_at_ms(&self) -> Option<u64> {
        self.last_at_ms
    }

    /// Publish a real row. A row without a seq is not replayable and gets no invented marker.
    /// Eviction produces one gap frame before the event frame.
    pub(crate) fn push(&mut self, row: &Value) -> Vec<OpsFrame> {
        if Cursor::from_row(row).is_none() {
            return Vec::new();
        }
        let mut frames = Vec::new();
        if self.events.len() == OPS_REPLAY_CAPACITY {
            if let Some(evicted) = self
                .events
                .pop_front()
                .and_then(|row| Cursor::from_row(&row))
            {
                self.remember_gap(GapEvent::broadcast_lag(
                    &evicted.source,
                    evicted.device.as_deref(),
                    evicted.seq,
                    evicted.seq,
                ));
                frames.push(OpsFrame::Gap(self.gaps.back().unwrap().clone()));
                self.dropped += 1;
            }
        }
        self.events.push_back(row.clone());
        if let Some(at_ms) = row.get("at_ms").and_then(Value::as_u64) {
            self.last_at_ms = Some(at_ms);
        }
        frames.push(OpsFrame::Event(row.clone()));
        frames
    }

    /// Record a gap caused by a source outside the publish path (reset, lost heartbeat, relay down).
    #[allow(dead_code)]
    pub(crate) fn push_gap(&mut self, gap: GapEvent) {
        self.remember_gap(gap);
    }

    fn remember_gap(&mut self, gap: GapEvent) {
        if self.gaps.len() == OPS_GAP_HISTORY_CAPACITY {
            self.gaps.pop_front();
        }
        if let Some(last) = self.gaps.back_mut() {
            if last.source == gap.source && gap.from <= last.to + 1 {
                // A different reason must survive the fold; dropping it would make the gap look
                // like a single broadcast lag when a journal reset also happened (review fix F4).
                if last.reason != gap.reason {
                    last.prior_reasons.push(last.reason.to_owned());
                    last.reason = gap.reason;
                }
                last.prior_reasons.extend(gap.prior_reasons.iter().cloned());
                last.to = gap.to;
                last.count = (last.to.saturating_sub(last.from) + 1) as usize;
                last.coalesced += 1;
                return;
            }
        }
        self.gaps.push_back(gap);
    }

    pub(crate) fn gaps(&self) -> Vec<GapEvent> {
        self.gaps.iter().cloned().collect()
    }

    /// The newest `limit` rows, oldest first — the shape an open stream sends as its snapshot.
    /// The newest `limit` rows of one device, oldest first — the shape an open stream sends as its
    /// snapshot. An unscoped caller gets all rows but no handback cursor (see `resume`).
    pub(crate) fn snapshot_for(&self, device: Option<&str>, limit: usize) -> Vec<Value> {
        self.scoped(device)
            .into_iter()
            .rev()
            .take(limit)
            .rev()
            .cloned()
            .collect()
    }

    fn row_device(row: &Value) -> Option<&str> {
        row.get("device")
            .or_else(|| row.get("device_id"))
            .and_then(Value::as_str)
    }

    fn scoped(&self, device: Option<&str>) -> Vec<&Value> {
        self.events
            .iter()
            .filter(|row| device.is_none_or(|d| Self::row_device(row) == Some(d)))
            .collect()
    }

    /// Resume after a cursor. The cursor (or, for an open, the `?device=` scope) names the stream:
    /// rows and the returned cursor both come from that stream only, so a handback cursor can never
    /// send a client into another device's rows.
    pub(crate) fn resume(
        &self,
        cursor: Option<&Cursor>,
        device: Option<&str>,
        limit: usize,
    ) -> Resume {
        let in_scope = |row: &Value| match cursor {
            Some(want) => Cursor::from_row(row).is_some_and(|got| {
                got.source == want.source
                    && got.epoch == want.epoch
                    && got.boot == want.boot
                    && got.device == want.device
            }),
            None => device.is_none_or(|d| Self::row_device(row) == Some(d)),
        };
        let scoped: Vec<&Value> = self.events.iter().filter(|row| in_scope(row)).collect();
        let newest = scoped
            .last()
            .and_then(|row| Cursor::from_row(row))
            .map(|cursor| cursor.to_header());
        // An unscoped open has no honest handback cursor: require the client to name a device.
        let new_cursor = if cursor.is_none() && device.is_none() {
            None
        } else {
            newest
        };
        if cursor.is_none() {
            let events = self.snapshot_for(device, limit);
            let more = scoped.len() > events.len();
            return Resume {
                events,
                gaps: Vec::new(),
                new_cursor,
                more,
                rejected_cursor: false,
            };
        }
        let cursor = cursor.expect("checked above");
        let oldest = scoped.first().and_then(|row| Cursor::from_row(row));
        let mut gaps = Vec::new();
        if let Some(first) = oldest.as_ref() {
            if !cursor.same_stream(first) {
                gaps.push(GapEvent {
                    from: cursor.seq,
                    to: first.seq.max(cursor.seq),
                    count: 1,
                    reason: "journal_reset",
                    source: first.source.clone(),
                    boot: first.boot.clone(),
                    reread: Some(GapEvent::reread_for(
                        &first.source,
                        first.device.as_deref(),
                        first.seq,
                    )),
                    coalesced: 0,
                    prior_reasons: Vec::new(),
                });
            } else if cursor.seq < first.seq {
                gaps.push(GapEvent::broadcast_lag(
                    &first.source,
                    first.device.as_deref(),
                    cursor.seq + 1,
                    first.seq - 1,
                ));
            }
        } else if let Some(any) = self.events.front().and_then(Cursor::from_row) {
            gaps.push(GapEvent {
                from: cursor.seq,
                to: any.seq.max(cursor.seq),
                count: 1,
                reason: "journal_reset",
                source: any.source.clone(),
                boot: any.boot.clone(),
                reread: Some(GapEvent::reread_for(
                    &any.source,
                    any.device.as_deref(),
                    any.seq,
                )),
                coalesced: 0,
                prior_reasons: Vec::new(),
            });
        }
        // A cursor names a stream, not just a number: a device/epoch/boot mismatch must never
        // silently serve another stream's rows (review fix F2).
        let after = |row: &Value| Cursor::from_row(row).is_some_and(|c| c.seq > cursor.seq);
        let remaining = scoped.iter().filter(|row| after(row)).count();
        let events: Vec<Value> = scoped
            .iter()
            .filter(|row| after(row))
            .take(limit)
            .map(|row| (*row).clone())
            .collect();
        let more = remaining > events.len();
        Resume {
            events,
            gaps,
            new_cursor,
            more,
            rejected_cursor: false,
        }
    }

    /// Replay one bounded seq slice of the retained rows, oldest first. `from_seq`/`to_seq` are
    /// inclusive bounds over each row's own cursor seq (the same currency a gap's `from`/`to`
    /// speak); either side may be open. A `from_seq` that starts before the oldest retained
    /// in-scope row is an explicit `broadcast_lag` gap, never a silent short slice, and the
    /// buffer's remembered gaps that overlap the slice ride along (the same merge `/ops/query`
    /// makes). `more` says `limit` cut the slice, so the caller pages on with
    /// `from_seq = last seq + 1` under the same device scope.
    pub(crate) fn replay_slice(
        &self,
        device: Option<&str>,
        from_seq: Option<u64>,
        to_seq: Option<u64>,
        limit: usize,
    ) -> ReplaySlice {
        let scoped = self.scoped(device);
        let mut gaps: Vec<GapEvent> = self
            .gaps()
            .into_iter()
            .filter(|gap| gap.to >= from_seq.unwrap_or(0) && gap.from <= to_seq.unwrap_or(u64::MAX))
            .collect();
        if let Some(from) = from_seq {
            if let Some(first) = scoped.first().and_then(|row| Cursor::from_row(row)) {
                if from < first.seq {
                    let to = to_seq.map_or(first.seq - 1, |to| to.min(first.seq - 1));
                    if from <= to {
                        gaps.push(GapEvent::broadcast_lag(
                            &first.source,
                            first.device.as_deref(),
                            from,
                            to,
                        ));
                    }
                }
            }
        }
        let in_range: Vec<&Value> = scoped
            .into_iter()
            .filter(|row| {
                Cursor::from_row(row).is_some_and(|cursor| {
                    from_seq.is_none_or(|from| cursor.seq >= from)
                        && to_seq.is_none_or(|to| cursor.seq <= to)
                })
            })
            .collect();
        let more = in_range.len() > limit;
        let events: Vec<Value> = in_range.into_iter().take(limit).cloned().collect();
        let last_cursor = events
            .last()
            .and_then(Cursor::from_row)
            .map(|cursor| cursor.to_header());
        ReplaySlice {
            events,
            gaps,
            more,
            last_cursor,
        }
    }

    /// Bound a live subscriber's queue: on overflow emit one gap, drop the oldest, keep the socket.
    #[allow(dead_code)]
    pub(crate) fn enqueue(queue: &mut VecDeque<OpsFrame>, frame: OpsFrame) -> Option<GapEvent> {
        if queue.len() < OPS_SUBSCRIBER_CAPACITY {
            queue.push_back(frame);
            return None;
        }
        let source = match &frame {
            OpsFrame::Event(row) => row
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            OpsFrame::Gap(gap) => gap.source.clone(),
        };
        let evicted = queue.pop_front();
        queue.push_back(frame);
        let from = match &evicted {
            Some(OpsFrame::Event(row)) => Cursor::from_row(row).map(|c| c.seq).unwrap_or(0),
            Some(OpsFrame::Gap(gap)) => gap.from,
            None => 0,
        };
        let device = match &evicted {
            Some(OpsFrame::Event(row)) => Cursor::from_row(row).and_then(|c| c.device),
            _ => None,
        };
        Some(GapEvent::broadcast_lag(
            &source,
            device.as_deref(),
            from,
            from,
        ))
    }
}

/// What a resume answers. `rejected_cursor` stays false here; the handler flips it when the raw
/// header does not parse, so a malformed cursor is never silently treated as "start of time".
#[derive(Debug, Default)]
pub(crate) struct Resume {
    pub(crate) events: Vec<Value>,
    pub(crate) gaps: Vec<GapEvent>,
    pub(crate) new_cursor: Option<String>,
    pub(crate) more: bool,
    pub(crate) rejected_cursor: bool,
}

/// What a seq-slice replay answers: the retained rows in the slice (oldest first), the gaps that
/// bound or overlap it, whether `limit` cut it, and the last returned row's cursor.
#[derive(Debug, Default)]
pub(crate) struct ReplaySlice {
    pub(crate) events: Vec<Value>,
    pub(crate) gaps: Vec<GapEvent>,
    pub(crate) more: bool,
    pub(crate) last_cursor: Option<String>,
}

/// The authenticated principal behind an ops request, as the audit attributes it.
///
/// It is the server-derived [`crate::http::Operator::label`] vocabulary (`session`,
/// `access:<email>`, `proxy:<login>`), already bounded to 128 characters by that method. It is
/// carried apart from [`Viewer`] because a viewer's `id` may be asserted by a trusted proxy's
/// header (a migration path), while an audit actor must never be client free text.
#[derive(Clone, Debug, Default)]
pub(crate) struct Actor(pub(crate) Option<String>);

impl Actor {
    pub(crate) fn as_deref(&self) -> Option<&str> {
        self.0.as_deref()
    }
}

/// A viewer's grants. The default is deliberately the *narrowest* view: an anonymous caller gets
/// the redacted read only, and an authenticated operator gets what [`OpsPolicy`] allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Viewer {
    pub(crate) id: String,
    pub(crate) grants: Vec<String>,
}

impl Default for Viewer {
    fn default() -> Self {
        Self {
            id: "anonymous".to_owned(),
            grants: vec!["ops:view:redacted".to_owned()],
        }
    }
}

impl Viewer {
    pub(crate) const VIEW: &'static str = "ops:view";
    pub(crate) const REDACTED: &'static str = "ops:view:redacted";
    pub(crate) const TAKEOVER: &'static str = "ops:takeover";
    pub(crate) const HEARTBEAT: &'static str = "agent:heartbeat";

    /// The viewer an authenticated operator gets: a function of the principal and the server
    /// policy, never of a request header. The redacted read is always available; `view` adds the
    /// unredacted read and `takeover` the action grant.
    pub(crate) fn from_principal(operator: &Operator, policy: &OpsPolicy) -> Self {
        let mut grants = Vec::new();
        if policy.view {
            grants.push(Self::VIEW.to_owned());
        } else {
            grants.push(Self::REDACTED.to_owned());
        }
        if policy.takeover {
            grants.push(Self::TAKEOVER.to_owned());
        }
        Self {
            id: operator.label(),
            grants,
        }
    }

    /// Read the viewer id and comma/space separated grants from headers. This is a migration path
    /// only: the gate calls it solely for a peer that is the configured `--trusted-proxy`, which is
    /// expected to strip the client's copies. Without that flag these headers are inert, so a
    /// browser can no longer assert its own capabilities.
    pub(crate) fn from_headers(headers: &HeaderMap) -> Self {
        let id = headers
            .get("x-summrise-ops-viewer")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("anonymous")
            .to_owned();
        let raw = headers
            .get("x-summrise-ops-capability")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        let mut grants = Vec::new();
        for token in raw.split([',', ' ']) {
            let token = token.trim();
            if token.is_empty() {
                continue;
            }
            let canonical = match token {
                "view" | "ops:view" => Some(Self::VIEW),
                "view:redacted" | "ops:view:redacted" => Some(Self::REDACTED),
                "takeover" | "ops:takeover" => Some(Self::TAKEOVER),
                "agent:heartbeat" => Some(Self::HEARTBEAT),
                _ => None,
            };
            if let Some(canonical) = canonical {
                if !grants.iter().any(|g| g == canonical) {
                    grants.push(canonical.to_owned());
                }
            }
        }
        if grants.is_empty() {
            return Self {
                id,
                grants: vec![Self::REDACTED.to_owned()],
            };
        }
        Self { id, grants }
    }

    pub(crate) fn can(&self, grant: &str) -> bool {
        self.grants.iter().any(|g| g == grant)
    }

    /// Redaction is a server default, never a client toggle. `ops:view` is the only grant that
    /// lifts it, and asking for `full` without that grant keeps it on.
    pub(crate) fn redacted(&self) -> bool {
        !self.can(Self::VIEW) || self.can(Self::REDACTED)
    }
}

const SENSITIVE_KEYS: &[&str] = &[
    "token",
    "secret",
    "password",
    "authorization",
    "cookie",
    "set_cookie",
    "api_key",
    "apikey",
    "args",
    "arguments",
    "command",
    "body",
];

fn looks_secret(value: &str) -> bool {
    let prefixes = [
        "srm_",
        "sk-",
        "ghp_",
        "xoxb-",
        "akia",
        "-----BEGIN",
        "Bearer ",
    ];
    prefixes.iter().any(|prefix| value.contains(prefix))
}

fn redact_into(value: &mut Value, path: &str, touched: &mut Vec<String>) {
    let Value::Object(map) = value else {
        return;
    };
    let keys: Vec<String> = map.keys().cloned().collect();
    for key in keys {
        let child_path = if path.is_empty() {
            key.clone()
        } else {
            format!("{path}.{key}")
        };
        let Some(child) = map.get_mut(&key) else {
            continue;
        };
        match child {
            Value::Object(_) => redact_into(child, &child_path, touched),
            Value::Array(items) => {
                for (index, item) in items.iter_mut().enumerate() {
                    if item.is_object() {
                        redact_into(item, &format!("{child_path}[{index}]"), touched);
                    }
                }
            }
            Value::String(text) if SENSITIVE_KEYS.contains(&key.as_str()) || looks_secret(text) => {
                *text = "***".to_owned();
                touched.push(child_path);
            }
            _ => {}
        }
    }
}

/// Redact at publish, before a row reaches any viewer. The `redacted[]` list names touched fields;
/// a redacted viewer always carries it, even when the row had no secret, so the mode is visible.
pub(crate) fn redact_row(row: &Value, redacted: bool) -> Value {
    if !redacted {
        return row.clone();
    }
    let mut out = row.clone();
    let mut touched = Vec::new();
    redact_into(&mut out, "", &mut touched);
    if let Value::Object(map) = &mut out {
        map.insert("redacted".to_owned(), json!(touched));
    }
    out
}

/// Explicit refusals are built in [`capability::Refusal`] so the code and status stay together.
pub(crate) fn not_implemented(route: &'static str) -> Response {
    (
        axum::http::StatusCode::NOT_IMPLEMENTED,
        Json(json!({
            "error": "not_implemented",
            "route": route,
            "note": "registered in M0; implemented by the owning later stage"
        })),
    )
        .into_response()
}

pub(crate) fn ops_disabled() -> Response {
    (
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({
            "error": "ops_disabled",
            "flag": OPS_FLAG,
            "note": "legacy SSE /events and 1.5s polls are unchanged"
        })),
    )
        .into_response()
}

/// The answer for a query string that does not deserialize: a named JSON 400, never axum's
/// plain-text extractor rejection. The parameter shape is the route's contract, so a malformed
/// value is refused like `invalid_range` rather than leaking a serde detail to the client.
pub(crate) fn invalid_query() -> Response {
    (
        axum::http::StatusCode::BAD_REQUEST,
        Json(json!({ "error": "invalid_query" })),
    )
        .into_response()
}

/// The answer for a request body that is present but does not deserialize: the body twin of
/// [`invalid_query`], and the same named 400. An absent body is not this error; each route decides
/// whether no body is legal.
pub(crate) fn invalid_body() -> Response {
    (
        axum::http::StatusCode::BAD_REQUEST,
        Json(json!({ "error": "invalid_body" })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_table_covers_the_whole_namespace_once() {
        assert_eq!(OPS_ROUTES.len(), 9);
        let mut paths: Vec<&str> = OPS_ROUTES.iter().map(|r| r.path).collect();
        paths.sort_unstable();
        paths.dedup();
        assert_eq!(paths.len(), 9, "no route is registered twice");
        for expected in [
            "/ops/query",
            "/ops/events",
            "/ops/capability",
            "/ops/heartbeat",
            "/ops/frames",
            "/ops/replay",
            "/ops/frames/pack",
            "/ops/health",
            "/ops/takeover",
        ] {
            assert!(paths.contains(&expected), "{expected} is missing");
        }
        assert!(is_ops_path("/ops/query"));
        assert!(!is_ops_path("/events"));
        assert!(!is_ops_path("/audit"));
    }

    #[test]
    fn mode_parsing_is_fail_closed() {
        assert_eq!(OpsMode::parse(None), OpsMode::Off);
        for raw in [
            "", "off", "OFF", "shadow", "unknown", "on", "ON", " LOCAL ", "local ", " relay",
        ] {
            assert_eq!(OpsMode::parse(Some(raw)), OpsMode::Off, "raw={raw:?}");
        }
        assert_eq!(OpsMode::parse(Some("local")), OpsMode::Local);
        assert_eq!(OpsMode::parse(Some("relay")), OpsMode::Relay);
        assert!(!OpsMode::Off.streams_enabled());
        assert!(OpsMode::Local.streams_enabled());
        assert!(OpsMode::Relay.streams_enabled());
    }

    #[test]
    fn cursor_wire_round_trip_and_legacy_shape() {
        let cursor = Cursor {
            source: "device_journal".to_owned(),
            epoch: None,
            boot: Some("b1".to_owned()),
            device: Some("dev-a".to_owned()),
            seq: 42,
        };
        let header = cursor.to_header();
        assert_eq!(header, "ops:device_journal:-:b1:dev-a:42");
        assert_eq!(Cursor::parse(&header), Some(cursor.clone()));
        let legacy = Cursor::parse("device:dev-a:7").unwrap();
        assert_eq!(legacy.seq, 7);
        assert_eq!(legacy.device.as_deref(), Some("dev-a"));
        assert_eq!(Cursor::parse("nonsense"), None);
        assert_eq!(Cursor::parse("ops:device_journal:-:b1:dev-a:x"), None);
        assert_eq!(
            Cursor::from_row(
                &json!({"source":"device_journal","boot":"b1","device":"dev-a","seq":42})
            ),
            Some(cursor.clone())
        );
        // A cursor from another device is a different stream, never a silent resume.
        let other = Cursor::parse("ops:device_journal:-:b1:dev-b:42").unwrap();
        assert!(!cursor.same_stream(&other));
        assert!(Cursor::from_row(&json!({"source":"x"})).is_none());
    }

    #[test]
    fn gap_wire_shape_is_the_client_contract() {
        let gap = GapEvent::broadcast_lag("device_journal", Some("d"), 4, 6);
        let wire = OpsFrame::Gap(gap).into_value();
        assert_eq!(wire["gap"]["from"], 4);
        assert_eq!(wire["gap"]["to"], 6);
        assert_eq!(wire["gap"]["count"], 3);
        assert_eq!(wire["gap"]["reason"], "broadcast_lag");
        assert_eq!(
            wire["gap"]["reread"],
            "/ops/query?after=ops:device_journal:-:-:d:3&device=d"
        );
        assert!(wire["gap"].get("coalesced").is_none());
        assert!(wire["gap"].get("prior_reasons").is_none());
    }

    #[test]
    fn subscriber_queue_stops_at_256_and_emits_one_gap() {
        let mut queue = VecDeque::new();
        let mut last_gap = None;
        for seq in 1..=OPS_SUBSCRIBER_CAPACITY + 1 {
            let row = json!({"source":"device_journal","boot":"b1","seq":seq});
            if let Some(gap) = OpsBuffer::enqueue(&mut queue, OpsFrame::Event(row)) {
                last_gap = Some(gap);
            }
        }
        assert_eq!(queue.len(), OPS_SUBSCRIBER_CAPACITY);
        let gap = last_gap.expect("overflow emits one gap, not silent lag");
        assert_eq!(gap.reason, "broadcast_lag");
        assert_eq!(gap.count, 1);
    }

    #[test]
    fn an_unscoped_open_hands_back_no_cursor() {
        let mut buffer = OpsBuffer::new();
        buffer.push(&json!({"source":"device_journal","boot":"b1","device":"dev-a","seq":1}));
        buffer.push(&json!({"source":"device_journal","boot":"b1","device":"dev-b","seq":2}));
        let open = buffer.resume(None, None, 50);
        assert_eq!(open.events.len(), 2);
        assert!(
            open.new_cursor.is_none(),
            "no device means no honest handback"
        );

        let scoped = buffer.resume(None, Some("dev-a"), 50);
        assert_eq!(scoped.events.len(), 1);
        assert_eq!(scoped.events[0]["device"], "dev-a");
        assert_eq!(
            scoped.new_cursor.as_deref(),
            Some("ops:device_journal:-:b1:dev-a:1")
        );
    }

    #[test]
    fn another_devices_cursor_never_resumes_this_devices_rows() {
        let mut buffer = OpsBuffer::new();
        for seq in 1..=4 {
            buffer.push(&json!({
                "source":"device_journal","boot":"b1","device":"dev-a","seq":seq
            }));
            buffer.push(&json!({
                "source":"device_journal","boot":"b1","device":"dev-b","seq":seq
            }));
        }
        let cursor = Cursor::parse("ops:device_journal:-:b1:dev-b:2").unwrap();
        let resume = buffer.resume(Some(&cursor), None, 50);
        assert!(resume.events.iter().all(|row| row["device"] == "dev-b"));
        assert_eq!(resume.gaps, Vec::new(), "same device resumes without a gap");

        let wrong = Cursor::parse("ops:device_journal:-:b1:dev-c:2").unwrap();
        let resume = buffer.resume(Some(&wrong), None, 50);
        assert_eq!(resume.gaps[0].reason, "journal_reset");
        assert!(
            resume.gaps[0]
                .reread
                .as_deref()
                .is_some_and(|url| url.contains("device=dev-a")),
            "the reread points at the retained stream's device"
        );
    }

    #[test]
    fn folding_a_different_reason_keeps_it_in_prior_reasons() {
        let mut buffer = OpsBuffer::new();
        buffer.push_gap(GapEvent::broadcast_lag("device_journal", Some("d"), 1, 2));
        buffer.push_gap(GapEvent {
            from: 3,
            to: 4,
            count: 2,
            reason: "relay_down",
            source: "device_journal".to_owned(),
            boot: None,
            reread: None,
            coalesced: 0,
            prior_reasons: Vec::new(),
        });
        let gaps = buffer.gaps();
        assert_eq!(gaps.len(), 1, "adjacent gaps fold into one fact");
        assert_eq!(gaps[0].reason, "relay_down");
        assert_eq!(gaps[0].prior_reasons, vec!["broadcast_lag".to_owned()]);
        assert_eq!(gaps[0].count, 4);
    }

    #[test]
    fn explicit_gap_is_recorded_without_inventing_a_row() {
        let mut buffer = OpsBuffer::new();
        assert!(buffer.is_empty());
        buffer.push_gap(GapEvent::broadcast_lag("device_journal", None, 3, 4));
        assert!(buffer.is_empty(), "a gap is not a row");
        assert_eq!(buffer.gaps().len(), 1);
        assert_eq!(buffer.gaps()[0].source, "device_journal");
    }

    #[test]
    fn redaction_default_masks_secrets_and_names_fields() {
        let row = json!({
            "kind": "agent.step",
            "args": {"token": "srm_secret", "goal": "ship"},
            "detail": "Bearer sk-abcdef"
        });
        let red = redact_row(&row, true);
        assert_eq!(red["args"]["token"], "***");
        assert_eq!(red["detail"], "***");
        assert_eq!(red["args"]["goal"], "ship");
        assert!(red["redacted"].as_array().is_some_and(|a| !a.is_empty()));
        assert_eq!(redact_row(&row, false)["args"]["token"], "srm_secret");
    }
}
