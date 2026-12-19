//! Operator pause state: global `operator_paused` plus per-task pauses.
//!
//! Pause never changes a task's state (`running` stays `running`, `paused` is a flag) and never
//! cancels an in-flight call by itself. New AI calls are refused before authorization; page calls
//! are exempt. Only the local page sets/clears these flags.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde_json::{json, Value};

#[derive(Default)]
struct ControlInner {
    operator_paused: bool,
    /// task id → when it was paused (device clock, Unix ms).
    paused_tasks: BTreeMap<String, i64>,
    revision: u64,
}

/// The boot-scoped pause flags (`GET /api/local/operator` reads them).
#[derive(Default)]
pub(crate) struct OperatorControl {
    inner: Mutex<ControlInner>,
}

impl OperatorControl {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn is_operator_paused(&self) -> bool {
        self.lock().operator_paused
    }

    pub(crate) fn is_task_paused(&self, task_id: &str) -> bool {
        self.lock().paused_tasks.contains_key(task_id)
    }

    pub(crate) fn revision(&self) -> u64 {
        self.lock().revision
    }

    /// Set or clear the global pause. Answers `(changed, now_paused, revision)`.
    pub(crate) fn set_operator_paused(&self, paused: bool) -> (bool, bool, u64) {
        let mut inner = self.lock();
        let changed = inner.operator_paused != paused;
        if changed {
            inner.operator_paused = paused;
            inner.revision = inner.revision.saturating_add(1);
        }
        (changed, inner.operator_paused, inner.revision)
    }

    /// Set or clear one task's pause flag. Answers `(changed, revision)`.
    pub(crate) fn set_task_paused(&self, task_id: &str, paused: bool, now_ms: i64) -> (bool, u64) {
        let mut inner = self.lock();
        let changed = if paused {
            inner
                .paused_tasks
                .insert(task_id.to_owned(), now_ms)
                .is_none()
        } else {
            inner.paused_tasks.remove(task_id).is_some()
        };
        if changed {
            inner.revision = inner.revision.saturating_add(1);
        }
        (changed, inner.revision)
    }

    /// Clear one task's pause flag when the task is taken over or ended. Answers `changed`.
    pub(crate) fn clear_task_paused(&self, task_id: &str) -> bool {
        let mut inner = self.lock();
        let removed = inner.paused_tasks.remove(task_id).is_some();
        if removed {
            inner.revision = inner.revision.saturating_add(1);
        }
        removed
    }

    /// `operator.paused` snapshot fields for the operator read model.
    pub(crate) fn snapshot_json(&self) -> Value {
        let inner = self.lock();
        let paused_tasks: Vec<Value> = inner
            .paused_tasks
            .iter()
            .map(|(task_id, paused_at_ms)| {
                json!({ "task_id": task_id, "paused_at_ms": paused_at_ms })
            })
            .collect();
        json!({
            "revision": inner.revision,
            "operator_paused": inner.operator_paused,
            "paused_tasks": paused_tasks,
        })
    }

    /// The task ids currently paused by the operator.
    pub(crate) fn paused_task_ids(&self) -> Vec<String> {
        self.lock().paused_tasks.keys().cloned().collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ControlInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_flags_toggle_and_bump_the_revision_only_when_they_change() {
        let control = OperatorControl::new();
        assert_eq!(control.revision(), 0);
        assert!(!control.is_operator_paused());
        assert_eq!(control.set_operator_paused(true), (true, true, 1));
        assert_eq!(control.set_operator_paused(true), (false, true, 1));
        assert!(control.is_operator_paused());
        assert_eq!(control.set_operator_paused(false), (true, false, 2));
        assert_eq!(control.set_operator_paused(false), (false, false, 2));

        assert_eq!(control.set_task_paused("task-a", true, 1_000), (true, 3));
        assert_eq!(control.set_task_paused("task-a", true, 2_000), (false, 3));
        assert!(control.is_task_paused("task-a"));
        assert!(!control.is_task_paused("task-b"));
        assert!(control.clear_task_paused("task-a"));
        assert!(!control.clear_task_paused("task-a"));
        assert_eq!(control.revision(), 4);
        assert_eq!(control.paused_task_ids(), Vec::<String>::new());
    }

    #[test]
    fn the_snapshot_lists_paused_tasks_in_id_order_with_their_pause_time() {
        let control = OperatorControl::new();
        let _ = control.set_task_paused("task-b", true, 20);
        let _ = control.set_task_paused("task-a", true, 10);
        let snapshot = control.snapshot_json();
        assert_eq!(snapshot["revision"], 2);
        assert_eq!(snapshot["operator_paused"], false);
        assert_eq!(snapshot["paused_tasks"][0]["task_id"], "task-a");
        assert_eq!(snapshot["paused_tasks"][0]["paused_at_ms"], 10);
        assert_eq!(snapshot["paused_tasks"][1]["task_id"], "task-b");
    }
}
