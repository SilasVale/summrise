//! The browser entry's door: the flag, the state one call reads, and the one route.
//!
//! A child of [`super`]: this is where the door is armed (or not) from the process facts, and
//! where the two legs the call handler uses are wired in. A missing fact is one log line and no
//! door - a half-armed public call door is worse than none.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::routing::post;
use axum::Router;
use ed25519_dalek::VerifyingKey;

use super::call;
use super::dial::{CallForwarder, MeshCall};
use super::route::{route_source, RouteSource};
use crate::entry::directory::DirectoryStore;
use crate::entry::subkey::SubkeyTrust;

/// The documented flag. The browser call door is mounted by default when its facts exist
/// (pinned root key and mesh link, see [`from_config`]); only an explicit `=0` disables it,
/// the deployment rollback lever. There is no per-boot opt-in to remember.
pub(crate) const BROWSER_ENTRY_FLAG: &str = "SUMMRISE_P5_ENTRY";

/// The largest call body the door reads: the mesh's own frame ceiling, so a body the target could
/// never receive is refused before it is buffered.
const MAX_CALL_BYTES: usize = 1024 * 1024;

/// The flag's value as one pure decision, so a test never mutates the process environment.
pub(crate) fn p5_entry_from(value: Option<&str>) -> bool {
    value != Some("0")
}

/// Whether the browser entry is on in this process.
pub(crate) fn enabled() -> bool {
    p5_entry_from(std::env::var(BROWSER_ENTRY_FLAG).ok().as_deref())
}

/// Everything one browser call reads. Built by `serve_entry` from the process facts, or by a test.
pub(crate) struct BrowserEntry {
    /// The key every assertion is verified against and the root an epoch subkey must chain to
    /// (the console grant key), with the subkey revocation floor.
    pub subkey: SubkeyTrust,
    /// The pin this call checks against, or `None` to read the boot's pin at request time.
    ///
    /// Production passes `None`: the entry door starts before the console channel seeds the pin,
    /// and a door that captured an absent pin at startup would refuse every call forever. A test
    /// passes one so the fixture is explicit.
    pub pin: Option<crate::node::WorkspacePin>,
    /// This entry node's mesh peer id: the `caller` a route must name.
    pub peer_id: String,
    /// The router leg.
    pub routes: Arc<dyn RouteSource>,
    /// The dial leg.
    pub calls: Arc<dyn CallForwarder>,
    /// The data directory the one ingress row is written to.
    pub data: PathBuf,
    /// One-shot holder proofs, so a replayed assertion is refused here too.
    pub replay: crate::principal::ReplayLog,
    /// The entry directory: offers learned from verified route grants, answered
    /// through the protocol directory wire (see `super::directory`).
    pub directory: Arc<DirectoryStore>,
}

/// The browser call door: one bounded POST, and nothing else.
pub(crate) fn router(entry: Arc<BrowserEntry>) -> Router {
    Router::new()
        .route("/entry/mcp", post(call))
        .layer(DefaultBodyLimit::max(MAX_CALL_BYTES))
        .with_state(entry)
}

/// Build the door's state from the process facts, or `None` when the flag is off or a fact is
/// missing.
///
/// Every missing fact is one log line and no door: a half-armed public call door is worse than
/// none, and the flag-off process stays byte-for-byte what it was.
///
/// `root_anchor` is the **resolved** workspace root anchor the hub boot opened the control role
/// with (`hub::open` resolved it from `--root-public-key-file` / `control.root_public_key_file` /
/// the build pin). The browser door pins that same anchor, never a second derivation of the
/// build pin: a placeholder build with a configured anchor would otherwise turn the door off or
/// verify against the wrong root.
pub(crate) fn from_config(
    config: &crate::config::Config,
    control: Option<summrise_control::serve::ControlState>,
    root_anchor: Option<VerifyingKey>,
) -> Option<Arc<BrowserEntry>> {
    if !enabled() {
        return None;
    }
    let root_key = match root_anchor {
        Some(key) => key,
        None => {
            eprintln!(
                "summrise-device: the browser entry is off: no resolved workspace root anchor"
            );
            return None;
        }
    };
    let link = match crate::mesh::MeshLink::from_config(config) {
        Ok(Some(link)) => link,
        Ok(None) => {
            eprintln!("summrise-device: the browser entry is off: no mesh broker is configured");
            return None;
        }
        Err(error) => {
            eprintln!("summrise-device: the browser entry is off: {error}");
            return None;
        }
    };
    let peer_id = link.peer_id();
    let directory = Arc::new(DirectoryStore::new());
    let subkey = SubkeyTrust::from_process(root_key);
    Some(Arc::new(BrowserEntry {
        subkey,
        pin: None,
        peer_id,
        routes: route_source(control, directory.clone()),
        calls: Arc::new(MeshCall {
            dialer: tokio::sync::Mutex::new(crate::mesh::Dialer::new(
                link,
                crate::revocations::shared(&config.data),
            )),
            subkey,
        }),
        data: config.data.clone(),
        replay: crate::principal::ReplayLog::new(),
        directory,
    }))
}
