//! The hub entry's J-row reads (S4b): the hub audit index's four routes and the three internal
//! journal reads (`/journal/read`, `/journal/day`, `/audit/join`).
//!
//! Every route here is a hub-entry-only matrix row (class `Control`, owner S4b). The read gate is
//! the same operator assertion the M3b control mount verifies, with no body binding and no ingress
//! row: any verified workspace principal may read. A non-hub door or a door without read state
//! answers the closed gate, never a fallback relay.
//!
//! - `/audit*` answers in-process from the hub audit index (`<hub data>/audit.db`) and writes no
//!   audit row and no ingress row.
//! - `/journal/*` and `/audit/join` read one target through the internal unary mesh route
//!   (`journal.read`/`journal.day`/`journal.get`) and write exactly one `entry_route` ingress row
//!   per remote attempt. The hub's own device is read in-process: no ingress row, no mesh frame,
//!   no target pair.
//! - `/denials` is retired: the matrix no longer carries it, so it answers the door's unknown-route
//!   404 on every door. No console store is read.

mod audit;
mod auth;
mod control;
mod forward;
mod join;
mod journal;
mod presence;
mod resolve;
#[cfg(test)]
mod tests;

pub(crate) use control::ControlRead;
pub(crate) use forward::ProductionReadForwarder;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use summrise_bus::Bus;

use control::ReadControl;
use forward::ReadForwarder;

use crate::config::Role;
use crate::entry::door::{self, DoorState};
use crate::entry::routes;

/// The hub entry's read state: the control adapter, the optional mesh dialer, the hub's own bus
/// (for self reads) and the hub clock every read-time field uses.
pub(crate) struct ReadState {
    /// Device resolution, presence and the per-read child grant/route mint.
    pub(crate) control: Arc<dyn ReadControl>,
    /// The mesh dialer when this hub has a link and pinned trust; `None` makes remote reads the
    /// closed 503 `unavailable` (zero row/dial), never a fake answer.
    pub(crate) forwarder: Option<Arc<dyn ReadForwarder>>,
    /// The hub's own bus, for reads of the hub's own device (in-process, zero rows/pair).
    pub(crate) bus: Option<Arc<Bus>>,
    /// The hub clock, in Unix milliseconds, injectable so views and rows are deterministic.
    pub(crate) clock: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl ReadState {
    /// Build the production read state from the boot facts: the opened control state, the hub's
    /// pin and mesh link, the data directory and the hub's own bus.
    pub(crate) fn production(
        control: summrise_control::serve::ControlState,
        facts: &crate::entry::HubAuthFacts,
        mesh: Option<crate::mesh::MeshLink>,
        data: &std::path::Path,
        bus: Option<Arc<Bus>>,
    ) -> Self {
        let forwarder = match (mesh, facts.root_key) {
            (Some(link), Some(root_key)) => {
                let trust = crate::entry::subkey::SubkeyTrust {
                    root_key,
                    min_epoch: facts.subkey_min_epoch,
                };
                Some(Arc::new(ProductionReadForwarder::new(link, trust, data))
                    as Arc<dyn ReadForwarder>)
            }
            _ => None,
        };
        ReadState {
            control: Arc::new(ControlRead::new(control)),
            forwarder,
            bus,
            clock: Arc::new(|| crate::http::now_ms().max(0) as u64),
        }
    }

    /// The hub clock the read handlers use for `read_at_ms`, route minting and rows.
    pub(crate) fn now_ms(&self) -> u64 {
        (self.clock)()
    }
}

/// Whether a matrix row id is one of the seven J routes this module serves.
pub(crate) fn is_read_route(id: &str) -> bool {
    matches!(
        id,
        "audit.list"
            | "audit.export"
            | "audit.source"
            | "audit.day"
            | "journal.read"
            | "journal.day"
            | "audit.join"
    )
}

/// Dispatch one J-row request: hub/read-state gate, operator assertion, then the route's handler.
pub(crate) async fn handle(
    state: &DoorState,
    classified: &routes::Classified,
    request: axum::http::Request<Body>,
) -> Response {
    if state.role != Role::Hub {
        return super::mcp::wiring::gate_without_state(state.role);
    }
    let Some(reads) = state.reads.as_deref() else {
        return super::mcp::wiring::gate_without_state(state.role);
    };
    let (parts, _body) = request.into_parts();
    let route = classified.id;
    let path = parts.uri.path().to_owned();
    if let Err(response) = auth::verify_operator(state, &parts.method, &parts.headers, &path) {
        return response;
    }
    let now_ms = reads.now_ms();
    match route.as_str() {
        "audit.list" => audit::list(state, reads, &parts.uri, now_ms),
        "audit.export" => audit::export(state, reads, &parts.uri, now_ms),
        "audit.source" => audit::source(state, reads),
        "audit.day" => audit::day(state, reads, &parts.uri, now_ms),
        "journal.read" => journal::read(state, reads, route, &parts.uri, now_ms).await,
        "journal.day" => journal::day(state, reads, route, &parts.uri, now_ms).await,
        "audit.join" => join::audit_join(state, reads, route, &parts.uri, now_ms).await,
        _ => door::entry_error(StatusCode::NOT_IMPLEMENTED, "entry_not_routed", Some(route)),
    }
}

/// Parse one route's query string into its typed shape. A malformed query is a closed JSON 400,
/// never axum's plain-text rejection.
pub(super) fn parse_query<T: DeserializeOwned>(uri: &Uri) -> Result<T, summrise_control::ApiError> {
    axum::extract::Query::<T>::try_from_uri(uri)
        .map(|query| query.0)
        .map_err(|_| {
            summrise_control::ApiError::bad_request("invalid_query")
                .saying("the query string is not one this route reads")
        })
}

/// The closed 503 for a request that cannot run because this hub has no audit index or no read
/// state. It names the fact, never a fallback.
pub(super) fn unavailable() -> Response {
    summrise_control::ApiError::unavailable("unavailable")
        .saying("this hub cannot serve its audit reads; start the hub entry with its control role and audit index")
        .into_response()
}
