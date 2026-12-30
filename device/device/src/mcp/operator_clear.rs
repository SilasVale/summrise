//! Clear ended release/acceptance probe records from the page's retained task list.
//!
//! Split from `mcp/operator.rs` to keep that module within the monolith ratchet cap. The local
//! page route is `POST /api/local/operator/tasks/clear-tests {}` (`http/operator.rs`); the release
//! cleanup (`summrise-ops release-cleanup`) calls the same route after ending its running probes.

use serde_json::{json, Value};
use summrise_core::{TaskId, TaskOrigin};

use super::operator::audit_unavailable_error;
use super::DeviceServer;
use crate::operator::events::EmittedRow;
use crate::operator::OperatorError;
use crate::txns::Task;

impl DeviceServer {
    /// `POST /api/local/operator/tasks/clear-tests`: remove ended release/acceptance probe tasks
    /// from this boot's retained task list and audit `operator.tasks_cleared`.
    ///
    /// Only `origin=api` tasks that are already ended and carry an explicit probe marker — the
    /// release-probe client (`Summrise Release Probe …`) or an `R-3 … probe` title — are removed.
    /// A real task that merely happens to start with `Release` is kept. Running tasks, operator
    /// work and automatic-task records stay
    /// untouched. The task's audit rows and its transaction record are kept; only the page-facing
    /// task record and its recent call cards go.
    pub(crate) async fn operator_clear_test_tasks(&self) -> Result<Value, OperatorError> {
        let now_ms = crate::http::now_ms();
        let tasks = self.txns.tasks();
        let probes: Vec<&Task> = tasks.iter().filter(|task| is_test_task(task)).collect();
        let kept_running = probes.iter().filter(|task| !task.state.is_ended()).count();
        let ids: Vec<TaskId> = probes
            .iter()
            .filter(|task| task.state.is_ended())
            .map(|task| task.id.clone())
            .collect();
        let row = EmittedRow::new(
            "operator.tasks_cleared",
            "local",
            self.operator.device_id(),
            json!({
                "count": ids.len(),
                "task_ids": ids.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
                "kept_running": kept_running,
                "at_ms": now_ms,
            }),
        );
        if !self.emit_operator(row, now_ms).await {
            return Err(audit_unavailable_error());
        }
        let cleared = self.txns.remove_ended_tasks(&ids);
        self.calls.remove_tasks(&cleared);
        Ok(json!({
            "v": 1,
            "ok": true,
            "cleared": cleared.len(),
            "task_ids": cleared.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
            "kept_running": kept_running,
            "at_ms": now_ms,
        }))
    }
}

/// Whether a task is a release/acceptance probe: an explicit (`api`) task with the release probe
/// client or an `R-3 … probe` title. A bare `Release…` title is not a marker — a real task can
/// legitimately start with that word, so it is kept. The clear route may remove only the ended
/// ones; a running probe is counted and kept.
fn is_test_task(task: &Task) -> bool {
    if task.origin != TaskOrigin::Api {
        return false;
    }
    if task
        .client
        .as_ref()
        .is_some_and(|client| client.name.starts_with("Summrise Release Probe"))
    {
        return true;
    }
    let title = task.title.trim();
    title.starts_with("R-3 ") && title.to_ascii_lowercase().contains("probe")
}
