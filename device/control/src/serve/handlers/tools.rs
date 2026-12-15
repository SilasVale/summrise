//! The static tool catalogue (`GET /tools`): the registry the grant form reads.
//!
//! Ported from the console's `http/tools.rs`. The console's live `GET /fleet/:id/tools`
//! handler (over a device channel) is retired with that route (Lead D1 / S5) and is not moved
//! here; `/tools` never falls back to a live read and a live read never falls back to `/tools`.

use axum::extract::State;
use axum::Json;

use super::super::state::{ControlCaller, ControlState};
use super::super::wire::ToolView;

/// `GET /tools`: the static capability registry, as the grant form reads it.
pub async fn tool_catalogue(
    State(_state): State<ControlState>,
    _caller: ControlCaller,
) -> Json<Vec<ToolView>> {
    let tools = summrise_core::registry::CAPABILITIES
        .iter()
        .flat_map(|capability| capability.tools)
        .map(|tool| ToolView {
            name: tool.name,
            destructive: tool.destructive,
            description: tool.description,
        })
        .collect();
    Json(tools)
}
