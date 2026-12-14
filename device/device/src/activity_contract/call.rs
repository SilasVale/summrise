//! Call pairing, status and summary helpers.
//!
//! Extracted from the parent `activity_contract` module; the parent re-exports
//! them, so every existing path is unchanged.

use std::collections::HashMap;

use super::{AuditLineV1, CallStatus};

/// The source fields needed to pair audit calls without importing an adapter's row type.
pub(crate) trait CallPairLine {
    fn call_id(&self) -> Option<u64>;
    fn event_kind(&self) -> Option<&str>;
}

/// One begin position and its optional end position in the source audit window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CallPairIndices {
    pub(crate) begin: usize,
    pub(crate) end: Option<usize>,
}

impl CallPairLine for AuditLineV1 {
    fn call_id(&self) -> Option<u64> {
        Some(self.id)
    }

    fn event_kind(&self) -> Option<&str> {
        Some(self.event.as_str())
    }
}

/// Pair begins in source order. A repeated id starts a new call; an unattached end stays orphaned.
pub(crate) fn call_pair_indices<T: CallPairLine>(audit: &[T]) -> Vec<CallPairIndices> {
    let mut calls: Vec<CallPairIndices> = Vec::new();
    let mut pending: HashMap<u64, usize> = HashMap::new();
    for (index, line) in audit.iter().enumerate() {
        let Some(id) = line.call_id() else {
            continue;
        };
        match line.event_kind() {
            Some("begin") => {
                pending.insert(id, calls.len());
                calls.push(CallPairIndices {
                    begin: index,
                    end: None,
                });
            }
            Some("end") => {
                if let Some(call) = pending.remove(&id).and_then(|index| calls.get_mut(index)) {
                    call.end = Some(index);
                }
            }
            _ => {}
        }
    }
    calls
}

pub(crate) fn call_pairs(audit: &[AuditLineV1]) -> Vec<(&AuditLineV1, Option<&AuditLineV1>)> {
    call_pair_indices(audit)
        .into_iter()
        .map(|pair| (&audit[pair.begin], pair.end.map(|index| &audit[index])))
        .collect()
}

pub(crate) fn is_polling_read(tool: &str) -> bool {
    matches!(
        tool,
        "terminal.read" | "terminal.resize" | "browser.cast" | "browser.screenshot"
    )
}

pub(crate) fn call_status(decision: Option<&str>, ended: bool, ok: Option<bool>) -> CallStatus {
    // An explicitly unknown decision stays unknown; it is never upgraded to success.
    if decision == Some("unknown") {
        CallStatus::Unknown
    } else if matches!(decision, Some("deny" | "ask")) {
        CallStatus::Refused
    } else if !ended {
        CallStatus::Running
    } else if ok == Some(true) {
        CallStatus::Ok
    } else {
        CallStatus::Failed
    }
}

pub(crate) fn event_summary(tool: &str, args: &str) -> String {
    let argument = |name: &str| {
        args.split_whitespace()
            .find_map(|part| part.strip_prefix(name))
            .filter(|value| !value.is_empty())
    };
    match tool {
        "browser.open" => argument("url=")
            .map(|url| format!("Opened {url}"))
            .unwrap_or_else(|| "Opened a browser page".to_owned()),
        "browser.eval" => "Operated a browser page".to_owned(),
        "terminal.write" => "Typed into a terminal".to_owned(),
        "terminal.create" => "Opened a terminal".to_owned(),
        "terminal.close" => "Closed a terminal".to_owned(),
        "browser.navigate" => "Navigated a browser page".to_owned(),
        "browser.close" => "Closed a browser tab".to_owned(),
        "browser.shutdown" => "Stopped the browser".to_owned(),
        "files.read" => "Read a file".to_owned(),
        "files.write" => "Wrote a file".to_owned(),
        "files.list" => "Listed files".to_owned(),
        "runs.exec" => "Ran a command".to_owned(),
        "runs.list" => "Listed runs".to_owned(),
        "runs.get" => "Read a run".to_owned(),
        "runs.status" => "Checked a run's status".to_owned(),
        "forward.add" => "Added a forward rule".to_owned(),
        "forward.remove" => "Removed a forward rule".to_owned(),
        "forward.list" => "Listed forward rules".to_owned(),
        "monitor.add" => "Started watching an endpoint".to_owned(),
        "monitor.remove" => "Stopped watching an endpoint".to_owned(),
        "monitor.list" => "Listed watches".to_owned(),
        "monitor.probe" => "Probed an endpoint".to_owned(),
        "monitor.status" => "Read a watch's status".to_owned(),
        "screen.capture" => "Captured the screen".to_owned(),
        "state.get" => "Read device state".to_owned(),
        // Unknown tools keep their raw name; no meaning is invented for them.
        _ => tool.to_owned(),
    }
}
