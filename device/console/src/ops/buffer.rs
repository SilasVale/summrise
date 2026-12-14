//! The bounded replay/subscriber buffer shared by every `/ops/*` handler.
//!
//! One ring of event rows plus one of gap facts, both bounded: a full queue emits one gap and
//! keeps the connection, and older gaps are coalesced rather than dropped silently.

use std::collections::VecDeque;

use serde_json::Value;

use super::{
    Cursor, GapEvent, OpsFrame, ReplaySlice, Resume, OPS_GAP_HISTORY_CAPACITY, OPS_REPLAY_CAPACITY,
    OPS_SUBSCRIBER_CAPACITY,
};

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
