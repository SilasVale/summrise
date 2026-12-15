//! The headers and wire bounds the ops doors share.
//!
//! Moved verbatim out of `ops_console.rs`; every name is re-exported from the parent, so the
//! `crate::ops_console::…` paths over them are unchanged.

use summrise_protocol::MAX_CREDENTIAL_BYTES;

/// The header the console's grant travels in, on the `/ops/frames` upgrade request.
pub(crate) use summrise_core::grant::CONSOLE_GRANT_HEADER;

/// The header that carries the C1 credential on `/ops/frames` and the panel grant door.
pub(crate) const PRINCIPAL_CREDENTIAL_HEADER: &str = "x-summrise-principal-credential";

/// The same wire bound as a frame's credential: one value, at most 8192 bytes.
#[allow(dead_code)]
pub(crate) const MAX_CREDENTIAL_HEADER_BYTES: usize = MAX_CREDENTIAL_BYTES;

/// The largest grant header the device reads. The console's envelope is a few hundred bytes; the
/// bound keeps an unauthenticated caller from making the device parse an arbitrarily large string.
#[allow(dead_code)]
pub(crate) const MAX_GRANT_HEADER_BYTES: usize = 4096;

/// The one tool `/ops/frames` needs: the registry name the console signs into the grant.
#[allow(dead_code)]
pub(crate) const OPS_FRAMES_TOOL: &str = "browser.cast";
