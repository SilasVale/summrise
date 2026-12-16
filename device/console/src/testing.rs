//! Test-only seeding seams for the console's kept-route tests.
//!
//! C5b M3b moved enrollment, device registration, grants and token minting onto the control role
//! (C3), and the console's routes for them are gone (C3b). S5 P4 retired the device channel and
//! the entry stream carrier with the channel stack, so the only seeding seam left is a registered
//! device for the `/health` count and the in-process entry-principal identity `/installer*` takes.
//! Their integration tests seed that store here instead of through the removed HTTP route, because
//! the console cannot mount the control router (`summrise_control::{serve, preauth, token,
//! identity}` are not part of the console's world) and `Console::inner` is crate-private.
//!
//! **This module is test-only and transitional.** Nothing in production calls it; the binary
//! never mounts it, it is not a route and it is not part of `registered_route_paths` or the route
//! document. It exists only for `tests/**` and `#[cfg(test)]` callers and retires with the console
//! (C5e).

use axum::http::StatusCode;

use crate::http::EntryPrincipal;
use crate::workspace::PrincipalId;
use crate::Console;

/// Map a domain error to the test helper's `Err` text.
fn refusal(error: impl std::fmt::Debug) -> String {
    format!("{error:?}")
}

/// Register one device in the local workspace, as `POST /devices` did: the registry row (with the
/// token hash), one `register` audit row and the fleet-changed fact.
///
/// `public_key` is the device's Ed25519 public key as lowercase hex; its canonical id is derived
/// from the key, exactly as registration canonicalised it. Returns the registered device id.
pub async fn seed_device(
    console: &Console,
    public_key: &str,
    name: Option<&str>,
    token: &[u8; 32],
    now_ms: u64,
) -> Result<String, String> {
    let device = {
        let mut registry = console
            .inner
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        registry
            .register(
                public_key,
                public_key,
                name.map(str::to_owned),
                token,
                now_ms,
            )
            .map_err(refusal)?
    };
    console
        .inner
        .record("register", Some(&device.id), StatusCode::OK, None)
        .await;
    console.inner.audit.publish_fleet_changed();
    Ok(device.id)
}

/// The in-process entry principal seam: a request carrying this extension is the one operator
/// identity the console's surviving operator rows (`/installer*`) believe.
///
/// It is the existing entry seam, not a session replacement: no HTTP header, cookie or route can
/// produce the extension, the console keeps no browser session, and anonymous requests still get
/// 401 plus a denial row. Tests insert it with `Request::extensions_mut().insert(...)`.
pub fn entry_principal(principal: PrincipalId) -> EntryPrincipal {
    EntryPrincipal { principal }
}
