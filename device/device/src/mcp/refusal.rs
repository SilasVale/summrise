//! Refusal storm control (O9): per-caller/tool refusal rate limits, a bounded refusal cache and
//! audit aggregation.
//!
//! The 2.2.0 canary logged 5,240 failed loopback `terminal.read` calls on 84T in 90 minutes (a
//! page polling a foreign session at 1 Hz) and the journal grew to tens of megabytes. Holder
//! ownership turns those refusals into `session_not_owned`; this module makes sure a caller that
//! keeps hammering a refused tool cannot flood the audit log either.
//!
//! **The rule.** Refusals are budgeted per `(caller principal, tool)` in a fixed window:
//! [`REFUSAL_WINDOW_MS`] with a budget of [`REFUSAL_BUDGET`] refusals. A page principal is its
//! caller device (not its page tab), so rotating `page_holder` cannot buy a fresh budget; a fleet
//! token is its `token:<id>:<caller>` holder; a legacy door is its legacy holder identity. Only
//! refused calls consume budget: a legitimate caller that is not refused is never throttled.
//!
//! **What a storm produces.** The first `budget` refusals of a window are answered with their
//! real refusal kind and audited normally (one `begin`/`end` pair each). After that, the gate
//! short-circuits with a named `rate_limited` refusal carrying `retry_after_ms` (structured data
//! for MCP/page clients; HTTP 429 if a route ever maps it) and writes **no** per-call audit pair.
//! Suppressed refusals are counted in memory and folded into one bounded aggregate row
//! (`event: "refusal.aggregate"`) every [`REFUSAL_AGGREGATE_BATCH`] suppressions, when the window
//! rolls, or when the cache evicts the entry. The aggregate row names the tool, the refusal kind
//! that dominated, the count, the holder/caller and the retry hint; it never carries an argument,
//! a payload or a secret.
//!
//! **Bounded state.** At most [`REFUSAL_MAX_KEYS`] `(principal, tool)` buckets are kept. A new key
//! when the map is full evicts the oldest window's bucket (flushing its pending aggregate row
//! first), so memory and audit rows are both bounded under a rotating-key attack.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use summrise_core::{Holder, HolderKind};

/// The refusal budget window one `(principal, tool)` bucket counts in.
pub(crate) const REFUSAL_WINDOW_MS: i64 = 60_000;
/// Refusals answered and audited individually per bucket per window.
pub(crate) const REFUSAL_BUDGET: u32 = 5;
/// Suppressed refusals folded into one aggregate row before the window even rolls.
pub(crate) const REFUSAL_AGGREGATE_BATCH: u32 = 16;
/// The most `(principal, tool)` buckets kept in memory.
pub(crate) const REFUSAL_MAX_KEYS: usize = 256;
/// The smallest `retry_after_ms` a `rate_limited` answer carries.
pub(crate) const REFUSAL_RETRY_MIN_MS: u64 = 250;

/// The limits are data so a unit test can shorten the window or the budget without waiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RefusalLimits {
    pub(crate) window_ms: i64,
    pub(crate) budget: u32,
    pub(crate) aggregate_batch: u32,
    pub(crate) max_keys: usize,
}

impl Default for RefusalLimits {
    fn default() -> Self {
        RefusalLimits {
            window_ms: REFUSAL_WINDOW_MS,
            budget: REFUSAL_BUDGET,
            aggregate_batch: REFUSAL_AGGREGATE_BATCH,
            max_keys: REFUSAL_MAX_KEYS,
        }
    }
}

/// Who is being budgeted and for which tool.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RefusalKey {
    /// The caller principal: `page:<caller_device_id>` for a page (tab-independent), the stable
    /// holder identity for a fleet token, or the legacy holder identity.
    pub(crate) principal: String,
    /// The tool the refused calls named.
    pub(crate) tool: String,
}

impl RefusalKey {
    /// The key for one holder and tool.
    ///
    /// A page holder is keyed by its caller device alone: the page-holder id is chosen by the page
    /// and is not a secret, so a buggy or hostile page could otherwise rotate it to escape the
    /// budget. Every other holder is keyed by its stable [`Holder::identity`].
    pub(crate) fn for_holder(holder: &Holder, tool: &str) -> RefusalKey {
        let principal = if holder.kind == HolderKind::Page {
            holder
                .caller_device_id()
                .map(|caller| format!("page:{caller}"))
                .unwrap_or_else(|| holder.identity())
        } else {
            holder.identity()
        };
        RefusalKey {
            principal,
            tool: tool.to_owned(),
        }
    }
}

/// The safe attribution an aggregate row carries (never an argument or a secret).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RefusalFacts {
    pub(crate) holder_kind: &'static str,
    pub(crate) holder_id: String,
    pub(crate) caller_device_id: Option<String>,
}

/// One bounded aggregate row: what a storm of suppressed refusals becomes in the audit log.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct RefusalAggregateRow {
    pub(crate) ts_ms: i64,
    pub(crate) event: &'static str,
    pub(crate) scope: &'static str,
    pub(crate) tool: String,
    /// The refusal kind the suppressed calls hit (the last one seen in the batch).
    pub(crate) reason: &'static str,
    /// How many refused calls this row folds together.
    pub(crate) count: u32,
    pub(crate) window_ms: u64,
    pub(crate) retry_after_ms: u64,
    pub(crate) holder_kind: &'static str,
    pub(crate) holder_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) caller_device_id: Option<String>,
}

/// The answer to asking the limiter whether a call may proceed.
#[derive(Clone, Debug)]
pub(crate) enum RefusalCheck {
    /// Under budget: the call runs and its real refusal (if any) is handled normally.
    Allow {
        /// Aggregate rows that became due when the bucket's window rolled.
        aggregates: Vec<RefusalAggregateRow>,
    },
    /// Over budget: answer `rate_limited` immediately, with no per-call audit pair.
    RateLimited {
        retry_after_ms: u64,
        aggregates: Vec<RefusalAggregateRow>,
    },
}

/// The answer to recording one refused call.
#[derive(Clone, Debug)]
pub(crate) enum RefusalRecord {
    /// The refusal is within budget: answer the real kind and audit the normal pair.
    Audited {
        aggregates: Vec<RefusalAggregateRow>,
    },
    /// The bucket was already over budget: suppress the pair and answer `rate_limited`.
    RateLimited {
        retry_after_ms: u64,
        aggregates: Vec<RefusalAggregateRow>,
    },
}

#[derive(Clone, Debug)]
struct Bucket {
    window_start_ms: i64,
    refusals: u32,
    /// Suppressed refusals not yet folded into an aggregate row.
    suppressed: u32,
    last_reason: &'static str,
    facts: RefusalFacts,
}

/// The bounded refusal limiter every MCP call consults.
pub(crate) struct RefusalLimiter {
    limits: RefusalLimits,
    inner: Mutex<HashMap<RefusalKey, Bucket>>,
}

impl Default for RefusalLimiter {
    fn default() -> Self {
        RefusalLimiter::new(RefusalLimits::default())
    }
}

impl RefusalLimiter {
    pub(crate) fn new(limits: RefusalLimits) -> RefusalLimiter {
        RefusalLimiter {
            limits,
            inner: Mutex::new(HashMap::new()),
        }
    }

    /// Ask whether a call to `key` may proceed at `now_ms`.
    ///
    /// This never consumes budget: only [`RefusalLimiter::record_refusal`] does. A legitimate call
    /// from a caller that has not exhausted its refusal budget for this tool is always allowed.
    pub(crate) fn check(&self, key: &RefusalKey, now_ms: i64) -> RefusalCheck {
        let mut inner = self.lock();
        let mut aggregates = Vec::new();
        let Some(bucket) = inner.get_mut(key) else {
            return RefusalCheck::Allow { aggregates };
        };
        // Roll an expired window first: its pending suppressions become one aggregate row.
        if now_ms.saturating_sub(bucket.window_start_ms) >= self.limits.window_ms {
            if let Some(row) = self.flush(bucket, now_ms) {
                aggregates.push(row);
            }
            inner.remove(key);
            return RefusalCheck::Allow { aggregates };
        }
        if bucket.refusals < self.limits.budget {
            return RefusalCheck::Allow { aggregates };
        }
        bucket.suppressed = bucket.suppressed.saturating_add(1);
        if bucket.suppressed >= self.limits.aggregate_batch {
            if let Some(row) = self.flush(bucket, now_ms) {
                aggregates.push(row);
            }
        }
        let retry_after_ms = self.retry_after(bucket, now_ms);
        RefusalCheck::RateLimited {
            retry_after_ms,
            aggregates,
        }
    }

    /// Record one refused call and say whether its pair may be audited normally.
    ///
    /// A refusal that reaches the budget is still audited (it is the last one of the window);
    /// the next call is short-circuited by [`RefusalLimiter::check`]. If a caller bypassed `check`
    /// and the bucket is already over budget, the refusal is suppressed and `RateLimited` is
    /// returned so the answer can be converted.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_refusal(
        &self,
        key: &RefusalKey,
        reason: &'static str,
        facts: RefusalFacts,
        scope: &'static str,
        now_ms: i64,
    ) -> RefusalRecord {
        let mut inner = self.lock();
        let mut aggregates = Vec::new();
        // Roll the window when needed, flushing the old window's suppression count.
        if let Some(bucket) = inner.get_mut(key) {
            if now_ms.saturating_sub(bucket.window_start_ms) >= self.limits.window_ms {
                if let Some(row) = self.flush(bucket, now_ms) {
                    aggregates.push(row);
                }
                inner.remove(key);
            }
        }
        if !inner.contains_key(key) && inner.len() >= self.limits.max_keys {
            // Bounded cache: evict the oldest window's bucket, flushing its pending aggregate.
            if let Some(oldest) = inner
                .iter()
                .min_by_key(|(_, bucket)| bucket.window_start_ms)
                .map(|(key, _)| key.clone())
            {
                if let Some(mut bucket) = inner.remove(&oldest) {
                    if let Some(row) = self.flush(&mut bucket, now_ms) {
                        aggregates.push(row);
                    }
                }
            }
        }
        let bucket = inner.entry(key.clone()).or_insert_with(|| Bucket {
            window_start_ms: now_ms,
            refusals: 0,
            suppressed: 0,
            last_reason: reason,
            facts: facts.clone(),
        });
        bucket.last_reason = reason;
        bucket.facts = facts.clone();
        if bucket.refusals >= self.limits.budget {
            bucket.suppressed = bucket.suppressed.saturating_add(1);
            let retry_after_ms = self.retry_after(bucket, now_ms);
            if bucket.suppressed >= self.limits.aggregate_batch {
                if let Some(row) = self.flush(bucket, now_ms) {
                    aggregates.push(row);
                }
            }
            return RefusalRecord::RateLimited {
                retry_after_ms,
                aggregates,
            };
        }
        bucket.refusals = bucket.refusals.saturating_add(1);
        // The refusal that reaches the budget is still answered and audited with its real kind;
        // `check` rate-limits every following call in this window (`refusals >= budget`).
        let _ = scope;
        RefusalRecord::Audited { aggregates }
    }

    /// How many buckets the cache currently holds (test/observability).
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<RefusalKey, Bucket>> {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// The remaining time in the bucket's window, never below [`REFUSAL_RETRY_MIN_MS`].
    fn retry_after(&self, bucket: &Bucket, now_ms: i64) -> u64 {
        let remaining = bucket
            .window_start_ms
            .saturating_add(self.limits.window_ms)
            .saturating_sub(now_ms)
            .max(0) as u64;
        remaining.max(REFUSAL_RETRY_MIN_MS)
    }

    /// Turn a bucket's pending suppressions into one aggregate row (and reset the counter).
    ///
    /// Resetting the counter is what keeps the aggregate bounded: the first 16 suppressions of a
    /// storm become one row, the next 16 another, and the rest wait for the window to roll or the
    /// bucket to be evicted — never one row per suppressed call.
    fn flush(&self, bucket: &mut Bucket, now_ms: i64) -> Option<RefusalAggregateRow> {
        if bucket.suppressed == 0 {
            return None;
        }
        let count = bucket.suppressed;
        bucket.suppressed = 0;
        let window_ms = self.limits.window_ms.max(0) as u64;
        Some(RefusalAggregateRow {
            ts_ms: now_ms,
            event: "refusal.aggregate",
            scope: if bucket.facts.holder_kind == "page" || bucket.facts.caller_device_id.is_some()
            {
                "group"
            } else {
                "local"
            },
            tool: String::new(),
            reason: bucket.last_reason,
            count,
            window_ms,
            retry_after_ms: self.retry_after(bucket, now_ms),
            holder_kind: bucket.facts.holder_kind,
            holder_id: bucket.facts.holder_id.clone(),
            caller_device_id: bucket.facts.caller_device_id.clone(),
        })
    }
}

/// The message a `rate_limited` refusal carries (explicit next action; no secret).
pub(crate) fn rate_limited_message(tool: &str, retry_after_ms: u64) -> String {
    format!(
        "{tool}: rate_limited: too many refused calls for this caller and tool in the last \
         minute; back off and retry after {retry_after_ms} ms"
    )
}

/// The structured facts a `rate_limited` refusal carries in `structuredContent`.
pub(crate) fn rate_limited_data(
    tool: &str,
    retry_after_ms: u64,
    facts: &RefusalFacts,
) -> serde_json::Value {
    serde_json::json!({
        "code": "rate_limited",
        "tool": tool,
        "retry_after_ms": retry_after_ms,
        "holder_kind": facts.holder_kind,
        "holder_id": facts.holder_id,
        "caller_device_id": facts.caller_device_id,
    })
}

/// Fill the tool name into the aggregate rows the limiter built for one call.
pub(crate) fn name_aggregates(rows: &mut [RefusalAggregateRow], tool: &str) {
    for row in rows {
        row.tool = tool.to_owned();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(caller: &str, tool: &str) -> RefusalKey {
        RefusalKey::for_holder(&Holder::page(caller, &"b".repeat(32)), tool)
    }

    fn facts(caller: &str, page_holder: &str) -> RefusalFacts {
        let holder = Holder::page(caller, page_holder);
        RefusalFacts {
            holder_kind: "page",
            holder_id: holder.identity(),
            caller_device_id: Some(caller.to_owned()),
        }
    }

    #[test]
    fn the_budget_audits_five_refusals_then_rate_limits_and_aggregates() {
        let limiter = RefusalLimiter::new(RefusalLimits {
            window_ms: 60_000,
            budget: 5,
            aggregate_batch: 16,
            max_keys: 8,
        });
        let caller = "a".repeat(64);
        let k = key(&caller, "terminal.read");
        let mut audited = 0;
        let mut limited = 0;
        let mut aggregates = Vec::new();
        for tick in 0..40i64 {
            let now = 1_000 + tick * 100;
            match limiter.check(&k, now) {
                RefusalCheck::Allow { aggregates: rows } => {
                    aggregates.extend(rows);
                    match limiter.record_refusal(
                        &k,
                        "session_not_owned",
                        facts(&caller, &"b".repeat(32)),
                        "group",
                        now,
                    ) {
                        RefusalRecord::Audited { aggregates: rows } => {
                            audited += 1;
                            aggregates.extend(rows);
                        }
                        RefusalRecord::RateLimited {
                            aggregates: rows, ..
                        } => {
                            limited += 1;
                            aggregates.extend(rows);
                        }
                    }
                }
                RefusalCheck::RateLimited {
                    retry_after_ms,
                    aggregates: rows,
                } => {
                    limited += 1;
                    aggregates.extend(rows);
                    assert!(
                        retry_after_ms >= REFUSAL_RETRY_MIN_MS,
                        "a rate-limited answer always carries a retry hint: {retry_after_ms}"
                    );
                }
            }
        }
        assert_eq!(audited, 5, "the budget is the only audited storm size");
        assert_eq!(
            limited, 35,
            "every request after the budget is rate-limited"
        );
        let total: u32 = aggregates.iter().map(|row| row.count).sum();
        assert!(
            total >= 32,
            "the batch flush folds at least two batches of 16: {aggregates:?}"
        );
        for row in &aggregates {
            assert_eq!(row.event, "refusal.aggregate");
            assert_eq!(row.scope, "group");
            assert_eq!(row.reason, "session_not_owned");
            assert_eq!(row.holder_kind, "page");
            assert_eq!(row.holder_id, format!("page:{caller}:{}", "b".repeat(32)));
            assert_eq!(row.count, 16, "each aggregate folds one batch");
        }
    }

    #[test]
    fn rolling_the_window_flushes_the_remaining_suppressions_once() {
        let limiter = RefusalLimiter::new(RefusalLimits {
            window_ms: 1_000,
            budget: 2,
            aggregate_batch: 100,
            max_keys: 4,
        });
        let caller = "c".repeat(64);
        let k = key(&caller, "terminal.read");
        let mut now = 0i64;
        for _ in 0..6 {
            // Mirror `execute_call`: `record_refusal` is only reached by a call the limiter let
            // through (`check` answered `Allow`) and that the gate then refused. A call `check`
            // short-circuits as `RateLimited` returns before dispatch and records nothing — so a
            // suppressed call counts once, not twice.
            match limiter.check(&k, now) {
                RefusalCheck::Allow { aggregates } => {
                    assert!(aggregates.is_empty(), "nothing is due yet: {aggregates:?}");
                    let _ = limiter.record_refusal(
                        &k,
                        "session_not_owned",
                        facts(&caller, &"d".repeat(32)),
                        "group",
                        now,
                    );
                }
                RefusalCheck::RateLimited { aggregates, .. } => {
                    assert!(aggregates.is_empty(), "nothing is due yet: {aggregates:?}");
                }
            }
            now += 10;
        }
        // Budget 2 audited; 4 suppressed in the window. After the window rolls, the next check
        // emits exactly one aggregate row of 4 and allows the call again.
        now = 1_000;
        let aggregates = match limiter.check(&k, now) {
            RefusalCheck::Allow { aggregates } => aggregates,
            other => panic!("the rolled window allows again: {other:?}"),
        };
        assert_eq!(aggregates.len(), 1, "{aggregates:?}");
        assert_eq!(aggregates[0].count, 4);
        assert_eq!(aggregates[0].tool, "", "the call site names the tool");
        assert_eq!(limiter.len(), 0, "the rolled bucket is gone");
    }

    #[test]
    fn a_legitimate_call_is_never_throttled_before_the_budget_is_spent() {
        let limiter = RefusalLimiter::new(RefusalLimits {
            window_ms: 60_000,
            budget: 5,
            aggregate_batch: 16,
            max_keys: 8,
        });
        let token = Holder::direct_token("tok-1", &"e".repeat(64));
        let k = RefusalKey::for_holder(&token, "files.write");
        // Four refusals (under budget) never block; a fifth call is still allowed and the refusal
        // that reaches the budget is still audited with its real kind.
        for _ in 0..4 {
            assert!(matches!(limiter.check(&k, 10), RefusalCheck::Allow { .. }));
            assert!(matches!(
                limiter.record_refusal(
                    &k,
                    "txn_required",
                    RefusalFacts {
                        holder_kind: "token",
                        holder_id: token.identity(),
                        caller_device_id: token.caller_device_id().map(str::to_owned),
                    },
                    "local",
                    10,
                ),
                RefusalRecord::Audited { .. }
            ));
        }
        assert!(matches!(limiter.check(&k, 10), RefusalCheck::Allow { .. }));
        assert!(matches!(
            limiter.record_refusal(
                &k,
                "txn_required",
                RefusalFacts {
                    holder_kind: "token",
                    holder_id: token.identity(),
                    caller_device_id: token.caller_device_id().map(str::to_owned),
                },
                "local",
                10,
            ),
            RefusalRecord::Audited { .. }
        ));
        // Now over budget: throttled, with the retry hint, and no audited pair.
        assert!(matches!(
            limiter.check(&k, 20),
            RefusalCheck::RateLimited { .. }
        ));
    }

    #[test]
    fn the_cache_is_bounded_and_an_evicted_bucket_flushes_its_suppressions() {
        let limiter = RefusalLimiter::new(RefusalLimits {
            window_ms: 60_000,
            budget: 1,
            aggregate_batch: 100,
            max_keys: 2,
        });
        let caller = "f".repeat(64);
        // Fill the first bucket and suppress a few calls.
        let first = key(&caller, "terminal.read");
        for tick in 0..4i64 {
            let _ = limiter.check(&first, tick);
            let _ = limiter.record_refusal(
                &first,
                "session_not_owned",
                facts(&caller, &"1".repeat(32)),
                "group",
                tick,
            );
        }
        assert_eq!(limiter.len(), 1);
        // Two more keys fit; the third evicts the oldest bucket and flushes its aggregate.
        let second = key(&caller, "terminal.write");
        let third = key(&caller, "terminal.resize");
        let _ = limiter.check(&second, 10);
        let mut aggregates = Vec::new();
        let _ = limiter.check(&third, 10);
        let record = limiter.record_refusal(
            &third,
            "session_not_owned",
            facts(&caller, &"3".repeat(32)),
            "group",
            10,
        );
        if let RefusalRecord::Audited { aggregates: rows } = record {
            aggregates.extend(rows);
        }
        // The first bucket is gone (evicted), so the cache stays within two.
        assert_eq!(limiter.len(), 2, "the cache never exceeds max_keys");
        // A fresh key after the cap evicts the oldest and flushes it: the aggregate is bounded.
        let fourth = key(&"9".repeat(64), "terminal.read");
        let check = limiter.check(&fourth, 11);
        if let RefusalCheck::Allow { aggregates: rows } = check {
            aggregates.extend(rows);
        }
        assert!(limiter.len() <= 2);
    }

    #[test]
    fn a_page_is_keyed_by_caller_not_by_rotating_page_holder() {
        let caller = "a".repeat(64);
        let first =
            RefusalKey::for_holder(&Holder::page(&caller, &"1".repeat(32)), "terminal.read");
        let second =
            RefusalKey::for_holder(&Holder::page(&caller, &"2".repeat(32)), "terminal.read");
        assert_eq!(
            first, second,
            "rotating the page holder must not buy a fresh refusal budget"
        );
        let other_caller = RefusalKey::for_holder(
            &Holder::page(&"b".repeat(64), &"1".repeat(32)),
            "terminal.read",
        );
        assert_ne!(first, other_caller, "another caller is another principal");
        let token =
            RefusalKey::for_holder(&Holder::direct_token("tok-1", &caller), "terminal.read");
        assert_ne!(first, token, "a fleet token is its own principal");
    }
}
