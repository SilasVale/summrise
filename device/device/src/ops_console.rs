//! The console's grant, as the device's `/ops/frames` handshake reads it.
//!
//! The frame channel is the one device route a console may open with something narrower than this
//! boot's panel token: a short-lived, single-use, frames-only grant that the console signs with the
//! same key the device already pins for every remote MCP frame. The device verifies it offline:
//! the signature against the pinned console key, the device the grant names, its expiry with the
//! clock-skew allowance, the tool the route serves, and the nonce that makes one consent one use.
//!
//! This is deliberately the same order and the same rules as [`crate::remote::admit`], so a
//! reviewer has one decision to hold rather than two that can drift. Two differences are the
//! route's, not the grant's: a build with no pinned key refuses here instead of trusting the
//! transport (the panel token is the alternative, and `/ops/frames` is loopback-only anyway), and
//! the only tool this route can use is `browser.cast`.

mod headers;

pub(crate) use headers::{
    CONSOLE_GRANT_HEADER, MAX_CREDENTIAL_HEADER_BYTES, MAX_GRANT_HEADER_BYTES, OPS_FRAMES_TOOL,
    PRINCIPAL_CREDENTIAL_HEADER,
};

// The legacy authorization helpers remain for their unit contracts and the future ops door;
// no current production door calls them. TODO(S4b/S5): wire or remove.
#[allow(dead_code)]
mod admission;

mod ingress;

pub(crate) use ingress::{ingress_refused_row, ingress_row};
