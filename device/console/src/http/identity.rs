//! The identity resolution behind every authenticated request: the entry principal the entry
//! dispatch verified in-process, and the device-token check the channel route makes.
//!
//! Split from `http.rs` as the identity half of one `impl Inner`. The console keeps no browser
//! session and has no cookie or bearer operator path: a header is never an identity here, and the
//! only operator identity is the [`crate::entry::EntryPrincipal`] extension. `http/writers.rs` is
//! the audit half of the same impl.

use axum::http::HeaderMap;

use super::{bearer_secret, lock, Inner};

impl Inner {
    /// The one identity read: an entry principal the entry dispatch verified.
    ///
    /// A header is never an identity here, and the console keeps no browser session. The
    /// extension exists only because the entry verified a signed assertion and inserted it before
    /// dispatching in-process; no HTTP header, cookie or route can produce it.
    pub(crate) fn identity_from(&self, entry: Option<&crate::entry::EntryPrincipal>) -> bool {
        entry.is_some()
    }

    /// Whether this request presents the device token issued at registration.
    pub(super) fn device_authorized(&self, device_id: &str, headers: &HeaderMap) -> bool {
        let Some(token) = bearer_secret(headers) else {
            return false;
        };
        lock(&self.devices).verify_token_for(device_id, &token, &self.workspace_id())
    }
}
