//! The MCP transports (`/mcp`, `/mcp/all`, `/mcp/:id`): the operator proxy, the standard
//! per-device transport and the aggregate token's one, with the aggregate device resolution they
//! share.
//!
//! Split from `http.rs` as the contiguous MCP section: the forwarding helper, the three handlers
//! and the aggregate helpers. The router in `http.rs` still owns the path registration; this
//! module owns the handler bodies and the shapes on their wire. Its reach into the parent is the
//! shared seams every operator route uses: `AppState`, the session/principal gates and the
//! `Reply`/`RequestAuth` channel vocabulary.

use super::aggregate_resolution::{
    aggregate_call_device, aggregate_service_uri, device_resolution_refusal,
    inline_aggregate_resolution, reply_holders, route_aggregate_device, take_aggregate_device,
    unknown_device_refusal, with_service_ref, workspace_policy_refusal, DeviceResolution,
};
use super::*;

mod aggregate;
mod aggregate_helpers;
mod proxy;
mod standard;

pub(super) use aggregate::*;
pub(super) use aggregate_helpers::*;
pub(super) use proxy::*;
pub(super) use standard::*;

#[cfg(test)]
mod tests;
