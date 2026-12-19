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
    /// The resolved role of this process (`node` or `hub`): the local entry reports it in
    /// `/health` and answers it in `/session`.
    pub(super) role: crate::config::Role,
    /// The retired public console origin: always `None` in 2.2.0 (a legacy `console.json` `url` is
    /// ignored), kept on the state for the retained legacy panel surface only. The local `/session`
    /// never reports it.
    pub(super) hub_origin: Option<String>,
    /// This boot's id, minted with the router. `/activity` cursors carry it, so a page left open
    /// across a device restart cannot mistake the new process's row numbering for the old one's.
    pub(super) boot: u64,
    /// The process's one audit, shared with the MCP service: panel operations are recorded there.
    pub(super) audit: std::sync::Arc<crate::mcp::Audit>,
    /// Whether the launcher started this process with a verified digest. Only then may a panel
    /// enrollment or `host.restart` restart it: a standalone app that exits would not come back.
    #[allow(dead_code)]
    pub(super) supervised: bool,
    /// What to do after a supervised enrollment wrote the console link, and after `host.restart`
    /// was allowed (the real hook exits after a short delay so the answer reaches the caller first;
    /// tests record the call).
    #[allow(dead_code)]
    pub(super) restart: restart::Hook,
    /// The bounded recent-call action-card ring, shared with the MCP service: the task read
    /// endpoint serves these cards from the same calls the journal/audit saw.
    pub(super) calls: Arc<crate::mcp::RecentCalls>,
    /// Local operator control (approval policy/pending, pause, take-over, in-flight calls,
    /// presence), shared with the one `DeviceServer` the MCP service serves.
    pub(super) operator: Arc<crate::operator::OperatorState>,
    /// The one `DeviceServer` this boot serves: the operator routes read handover/pause/cancel
    /// snapshots from it and run takeover/handback/end against the same registries as MCP calls.
    pub(super) server: Arc<crate::mcp::DeviceServer>,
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
    /// The live-run store (the same one `runs.*` tools use), read-only for observation frames.
    pub(super) runs: Arc<capabilities::runs::Runs>,
    /// The process-wide read-only observation lease registry (8 connections, 4 per task).
    pub(super) observe: Arc<crate::observe::ObservationHub>,
    /// The mesh session's shared dial handle, cloned from the slot `http::serve` publishes. The
    /// group client dials the group host's peer id on it (never a second mesh session under this
    /// device's identity); an empty slot means this process has no mesh link to dial with.
    pub(super) group_dial: crate::mesh::DialSlot,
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
}
