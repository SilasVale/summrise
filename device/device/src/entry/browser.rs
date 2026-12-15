//! The browser entry: the page this device serves posts its portable principal assertion, and the
//! entry node forwards the call over the mesh to the node the router names.
//!
//! The entry is a **forwarder**, never an authorization point. It verifies the assertion as a
//! fact (signature, holder proof, epoch, expiry, the request binding), writes one ingress/routing
//! row, dials the target and relays the answer. The target's one admission pass still runs the one
//! `authorize` and writes the one audit begin/end pair.
//!
//! The door is on by default (`SUMMRISE_P5_ENTRY=0` disables) when its facts exist, and the
//! entry's router answer is injected: the console issues the signed `RouteGrant` (P5-2's
//! `issue_route`), and this module only reads it. Without a console router leg the entry
//! directory (`super::directory`) still answers who offers a service — it never mints a route.

mod call;
mod dial;
mod door;
mod facts;
mod route;
#[cfg_attr(not(test), allow(dead_code))] // S1 target relay retired by S4; tests keep the seam
mod target;

#[cfg(test)]
mod tests;

pub(crate) use call::*;
#[cfg(test)]
pub(crate) use dial::*;
pub(crate) use door::*;
pub(crate) use facts::*;
#[cfg(test)]
pub(crate) use route::*;
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) use target::handle as target_handle;
