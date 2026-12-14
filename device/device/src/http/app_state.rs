//! The state every HTTP handler receives: one clone-cheap handle on the boot's services.
//!
//! Fields are `pub(super)` because the handlers live across the `http` subtree (panel doors,
//! router assembly, files/browser/terminal/txn submodules); no door outside `http` holds one.

use super::*;

/// Everything a handler needs: the state file, the token read once at startup, and the release this
/// process was started as (the fact health reports).
#[derive(Clone)]
pub(crate) struct AppState {
    /// The install token, or `None` when the file was missing or unusable. `None` fails closed:
    /// every protected request is 401 until the token file exists and the app is restarted.
    pub(super) token: Option<[u8; 32]>,
    pub(super) store: Store,
    /// The release facts from the launcher's argv, or the crate version for a standalone start.
    pub(super) release: Release,
    /// This boot's helper identity, or `None` when the helper is not in play. The helper is optional
    /// by design: without it the device still serves every tool, it just has no user-session browser.
    pub(super) helper: Option<Arc<helper::Helper>>,
    /// The data directory enrollment writes `console.json` and `console-token.json` under.
    pub(super) data: PathBuf,
    /// The sandboxed workspace the panel's Files pane lists. The shared root is deliberately absent:
    /// the panel's V1 listing names one root, so no request can ask for the other.
    pub(super) files_root: PathBuf,
    /// The port the listener binds. The rendered panel prints the MCP endpoint from it; the page
    /// cannot ask the browser its origin because the page is built before a browser sees it.
    pub(super) port: u16,
    /// This boot's panel token: 64 lowercase hex, minted once when the router is built. It is served
    /// only in the panel's HTML (a meta tag) and never in `/api/panel`, an error body, or a log line.
    pub(super) panel_token: String,
    /// Single-use bootstrap tickets for the device-local React page (panel-retirement S0/B5):
    /// ticket hex -> expiry epoch ms. Minted only to loopback + allowlisted-Host callers,
    /// redeemed once for the panel token, never logged and never written to disk.
    pub(super) bootstrap_tickets: Arc<std::sync::Mutex<std::collections::HashMap<String, u64>>>,
    /// This boot's id, minted with the router. `/activity` cursors carry it, so a page left open
    /// across a device restart cannot mistake the new process's row numbering for the old one's.
    pub(super) boot: u64,
    /// The process's one audit, shared with the MCP service: panel operations are recorded there.
    pub(super) audit: std::sync::Arc<crate::mcp::Audit>,
    /// Whether the launcher started this process with a verified digest. Only then may a panel
    /// enrollment or `host.restart` restart it: a standalone app that exits would not come back.
    pub(super) supervised: bool,
    /// What to do after a supervised enrollment wrote the console link, and after `host.restart`
    /// was allowed (the real hook exits after a short delay so the answer reaches the caller first;
    /// tests record the call).
    pub(super) restart: restart::Hook,
    /// The live terminal sessions, shared with the MCP service: the panel lists the same sessions an
    /// MCP client created, because they are the same machine's terminals.
    pub(super) terminal: Arc<terminal::PtyRegistry>,
    /// The live Browser registry, shared with the MCP service and retained by the run loop for
    /// shutdown. A panel poll and an MCP call therefore address the same Chrome pages and casts.
    pub(super) browser: Arc<browser::BrowserRegistry>,
    /// The process's transactions, shared with the MCP service: a panel operation is grouped under
    /// the same record a client's call would be.
    pub(super) txns: Arc<crate::txns::TxnRegistry>,
    /// The one boot-scoped pre-write baseline store, shared with the MCP service that captures at
    /// the `files.write` seam. The panel's diff handler below reads this same instance, not a
    /// snapshot, so a write made a moment ago is visible to the next diff request.
    pub(super) baselines: Arc<Baselines>,
    /// The process's event journal, when one opened. A panel operation is a call like any other, so
    /// its pair of `call.*` events goes here too: without it the person standing at the machine
    /// would be the one actor whose work the journal cannot show.
    pub(super) bus: Option<Arc<summrise_bus::Bus>>,
    /// What `/ops/frames` knows about the console: this device's id, the pinned console key, and the
    /// process's one grant-nonce log.
    pub(super) console_auth: crate::ops_console::ConsoleAuth,
}

impl AppState {
    /// Whether the request carries the install token, compared in constant time over its bytes.
    pub(super) fn authorized(&self, headers: &HeaderMap) -> bool {
        let Some(expected) = self.token else {
            return false;
        };
        let Some(presented) = bearer_token(headers) else {
            return false;
        };

        match decode_hex_32(presented) {
            Some(presented) => constant_time_eq(&presented, &expected),
            None => false,
        }
    }

    /// Whether the request carries this boot's panel token, compared in constant time over its
    /// decoded bytes. The token is served only in the loopback HTML, and a cross-site page cannot
    /// read it or set this header without a CORS preflight the device never grants.
    pub(super) fn panel_authorized(&self, headers: &HeaderMap) -> bool {
        let Some(presented) = headers
            .get(PANEL_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok())
        else {
            return false;
        };

        self.panel_token_matches(presented)
    }

    /// The same comparison for a token that travelled in the enrollment form instead of a header:
    /// an HTML form cannot set a custom header, and a cross-site page cannot read the hidden field.
    pub(super) fn panel_token_matches(&self, presented: &str) -> bool {
        let Some(presented) = decode_hex_32(presented.trim()) else {
            return false;
        };
        let expected =
            decode_hex_32(&self.panel_token).expect("the panel token is minted as 64 hex");

        constant_time_eq(&presented, &expected)
    }

    /// Whether the request carries a verified C1 principal credential for the panel door.
    ///
    /// The same dual-read `/api/activity` already runs: the credential is the
    /// `x-summrise-principal-credential` header (the bearer form the entry browser door and the
    /// ops door read, never the entry session cookie, whose proof the entry door builds for its
    /// own `page:` audience with its own holder key), verified against exactly this request in
    /// the one pass ([`authorize_page_api`] -> `admit_principal` ->
    /// `verify_with_key_for_request`), against the `panel:<device id>` target, this device's
    /// pinned workspace and the process's shared replay log - so a proof admitted at the panel
    /// cannot be replayed at the MCP door or vice versa. Only a principal admission counts: the
    /// legacy frames-only console grant is not a panel credential. Verification off
    /// (only an explicit `SUMMRISE_C1_VERIFY=0`) admits nothing here, exactly as at the
    /// other doors. No audit field changes: this check writes no row and the handlers
    /// audit as before.
    pub(super) fn panel_principal_admitted(
        &self,
        headers: &HeaderMap,
        request: &crate::principal::RequestBinding<'_>,
    ) -> bool {
        // No device id (identity unreadable) means this boot cannot name its own panel door:
        // `panel:` is not a target any assertion narrows to, so no principal is admitted. The
        // panel token path does not depend on this and is unaffected.
        let Some(device_id) = self.console_auth.device_id.as_deref() else {
            return false;
        };
        let target = format!("panel:{device_id}");
        let door = self.principal_door(&target);
        matches!(
            authorize_page_api(
                self.console_auth.c1_verify.then_some(&door),
                &self.console_auth,
                headers,
                request,
                now_ms().max(0) as u64,
            ),
            Ok(crate::ops_console::Admission::Principal(_))
        )
    }

    /// The principal door this boot serves for one request target: this device's workspace
    /// pin, the pinned console root key and the process-wide replay log.
    pub(super) fn principal_door<'a>(
        &'a self,
        target: &'a str,
    ) -> crate::remote::PrincipalDoor<'a> {
        crate::remote::PrincipalDoor::new(
            target,
            &self.console_auth.principal_replay,
            self.console_auth.key,
        )
    }

    /// The panel gate: this boot's panel token, or a verified principal for this request.
    ///
    /// The token is checked first and short-circuits, so a request carrying both never burns the
    /// holder proof's nonce on a call the token already authorized.
    pub(super) fn panel_authorized_or_principal(
        &self,
        headers: &HeaderMap,
        request: &crate::principal::RequestBinding<'_>,
    ) -> bool {
        self.panel_authorized(headers) || self.panel_principal_admitted(headers, request)
    }
}
