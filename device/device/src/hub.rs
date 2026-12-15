//! Hub role wiring: the one place the hub boot opens the control role and assembles the hub
//! entry's in-process facts.
//!
//! The role is decided by `<data>/role.json` (see [`crate::config::RoleConfig`]); this module
//! only acts on it. A node never calls [`open`] past the role check and never touches a control
//! store or the entry listener. A hub opens the control role before the entry binds, and any
//! failure there is a startup refusal (no partial hub).

use std::fmt;
use std::sync::Arc;

use summrise_protocol::{EntryCall, EntryReply};

use crate::config::{Config, Role};
use crate::entry::upstream::{ControlPlane, UpstreamError, UpstreamFuture};
use crate::entry::HubAuthFacts;

/// The hub role's opened runtime: what the serve path needs that only the hub has.
pub(crate) struct HubRuntime {
    /// The in-process facts the hub entry's browser gate and sign-in calls read.
    pub(crate) auth: HubAuthFacts,
}

/// Why the hub role could not open.
#[derive(Debug)]
pub(crate) enum HubError {
    /// The custody chain or a control-role bootstrap file could not be used.
    Custody(String),
    /// The one-shot `--designate-hub` command needs an argument that was not given.
    Usage(String),
}

impl fmt::Display for HubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HubError::Custody(detail) => {
                write!(f, "the hub control role cannot open: {detail}")
            }
            HubError::Usage(detail) => write!(f, "--designate-hub: {detail}"),
        }
    }
}

impl std::error::Error for HubError {}

/// The in-process control plane for exchange/refresh.
///
/// Until the control role's identity flow is wired, `call` answers the typed unavailable error;
/// the entry's `/auth` then refuses closed rather than falling back to a console link.
pub(crate) struct LocalControlPlane;

impl ControlPlane for LocalControlPlane {
    fn call<'a>(
        &'a self,
        _call: EntryCall,
    ) -> UpstreamFuture<'a, Result<EntryReply, UpstreamError>> {
        Box::pin(async { Err(UpstreamError::Unavailable) })
    }
}

impl HubRuntime {
    /// The in-process control plane for the entry's sign-in calls.
    pub(crate) fn control_plane(&self) -> Arc<dyn ControlPlane> {
        Arc::clone(&self.auth.control)
    }
}

/// Open the hub role when `config` names it; a node returns `Ok(None)` without touching any
/// control path or the entry port.
pub(crate) fn open(config: &Config) -> Result<Option<HubRuntime>, HubError> {
    if config.role.role != Role::Hub {
        return Ok(None);
    }
    let root_key = crate::console::pinned_console_key().ok();
    let min_epoch = config.role.control.min_epoch;
    let now = crate::http::now_ms().max(0) as u64;
    // The custody chain is checked before the entry binds: a broken pin or a revoked/expired
    // certificate is a startup refusal naming the file, never a fallback to the root.
    let subkey = crate::entry::subkey::load_pinned(&config.data, root_key, min_epoch, now)
        .map_err(HubError::Custody)?;
    let workspace_pin = crate::node::current_pin()
        .map(|pin| (pin.workspace().to_owned(), pin.grant_epoch()));
    let control: Arc<dyn ControlPlane> = Arc::new(LocalControlPlane);
    Ok(Some(HubRuntime {
        auth: HubAuthFacts {
            control,
            root_key,
            subkey,
            workspace_pin,
        },
    }))
}

/// The one-shot `--designate-hub` entry: bind an existing control store to this hub's node id.
///
/// The one-shot runs before serving and exits; it is the deliberate hub-move step. It never
/// bumps the epoch and never starts a listener.
pub(crate) async fn designate_from_args(
    args: &[std::ffi::OsString],
) -> Result<String, HubError> {
    let mut data: Option<std::path::PathBuf> = None;
    let mut iter = args.iter();
    while let Some(argument) = iter.next() {
        let text = argument.to_string_lossy();
        match text.as_ref() {
            "--designate-hub" => {}
            "--data" => {
                let value = iter
                    .next()
                    .ok_or_else(|| HubError::Usage("--data needs a directory".to_owned()))?;
                data = Some(std::path::PathBuf::from(value));
            }
            "--role" => {
                let value = iter
                    .next()
                    .ok_or_else(|| HubError::Usage("--role needs a value".to_owned()))?;
                if value.to_string_lossy() != "hub" {
                    return Err(HubError::Usage(
                        "--designate-hub requires the hub role".to_owned(),
                    ));
                }
            }
            other => {
                return Err(HubError::Usage(format!(
                    "unexpected argument '{other}' (usage: summrise-device --designate-hub --data <data>)"
                )))
            }
        }
    }
    let data = data
        .ok_or_else(|| HubError::Usage("needs --data <data> naming the hub's data directory".to_owned()))?;
    let _ = data;
    Err(HubError::Usage(
        "the control role is not wired in this build yet".to_owned(),
    ))
}
