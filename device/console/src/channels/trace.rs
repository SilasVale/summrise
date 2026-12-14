//! Trace minting and the relay filter it feeds.
//!
//! The console mints one `trace.call` per proxied exchange and remembers the ones it minted, so a
//! journal event the device relays back is not shown twice when it is the console's own call.
//! [`ChannelRegistry::mint_trace`] mints, [`ChannelRegistry::relays_call`] decides whether a
//! relayed event still needs the page, and [`ChannelRegistry::recording`] is the constructor that
//! gives a registry its audit sink and clock. The registry's fields stay in [`super`].

use std::sync::atomic::Ordering;

use serde_json::Value;

use crate::audit::Audit;

use super::{lock, ChannelRegistry};

/// How many of this process's traces the relay remembers.
///
/// The window only has to outlive the device's relay of a call's own pair, which happens within the
/// call itself; a thousand is many minutes of the busiest fleet measured, and keeps the set small.
const MINTED_TRACES: usize = 1024;

impl ChannelRegistry {
    /// The `trace.call` for one proxied exchange: this process's prefix, a counter, and nothing that
    /// can repeat after a restart.
    ///
    /// The console mints it, sends it on the frame, and writes it on the audit line; the device puts
    /// it on both halves of its journal pair. That one value is the only join the two records have —
    /// two clocks are not the same fact — and it is also how the relay recognises a call it already
    /// shows (see [`Self::relays_call`]).
    pub(crate) fn mint_trace(&self) -> String {
        let n = self.next_trace.fetch_add(1, Ordering::Relaxed);
        let trace = format!("{}-{n}", self.trace_prefix);
        let mut minted = lock(&self.minted_traces);
        minted.push_back(trace.clone());
        while minted.len() > MINTED_TRACES {
            minted.pop_front();
        }
        trace
    }

    /// Whether `trace.call` on a relayed journal event is one this console minted.
    ///
    /// True means the console's own audit line is already the operator's record of that call, so the
    /// device's half must not be relayed as well. False — including a trace this console did not
    /// mint — means the call came from the panel, a mesh peer or a loopback client, and the relay is
    /// the only way the page ever sees it.
    pub(super) fn relays_call(&self, event: &Value) -> bool {
        let call = event
            .pointer("/event/trace/call")
            .or_else(|| event.pointer("/trace/call"))
            .and_then(Value::as_str);
        match call {
            Some(call) => !lock(&self.minted_traces).iter().any(|trace| trace == call),
            None => true,
        }
    }

    /// The registry that records each channel's two boundaries in `audit`, on the console's clock.
    ///
    /// Without one (every unit test that only drives requests) a boundary is not written anywhere:
    /// the registry still works, it just leaves no record a restart can read.
    pub(crate) fn recording(
        audit: Audit,
        now: std::sync::Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        Self {
            audit: Some(audit),
            now,
            ..Self::new()
        }
    }
}
