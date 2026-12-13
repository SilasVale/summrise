//! SSH sessions (design §4.5): a remote shell with a pinned host key.
//!
//! The connection's trust is the host key, and it is pinned: the first connection to a
//! `host:port` records the key's SHA-256 fingerprint in `<data>/known_hosts.json` and proceeds
//! (trust on first use); every later connection must present the same key. A changed key is
//! **never** accepted automatically — it is a typed refusal naming the host and both fingerprints,
//! raised during the key exchange, before any credential is sent. A caller that already knows the
//! fingerprint can pass it as `host_key`; the pin is then compared instead of recorded, and a
//! mismatch is refused before authentication.
//!
//! The store is read and written under one lock, so two first-time connections cannot lose one
//! another's entry to a read-modify-write. A store that exists but cannot be parsed fails closed:
//! a half-written file must not silently become an empty trust table, because that would re-open
//! the window a changed key was refused to close.

use crate::capabilities::terminal::{PortArg, PtyCreateArgs, SshTarget};
use crate::mcp::ToolError;

mod connect;
mod handler;
mod key;
mod known_hosts;
mod session;
mod types;

pub use connect::{connect, open, open_forward};
pub use handler::ClientHandler;
pub use known_hosts::KnownHosts;
pub use session::{SshReader, SshSession};
pub use types::{Auth, SshError};

/// The SSH arm of `terminal.create` argument parsing: refuse a pty-only shell field, require the
/// target's host, TCP port, user and auth, and keep an explicit host key when the caller sent one.
pub(super) fn ssh_target<'a>(
    arguments: &'a PtyCreateArgs,
    tool: &str,
) -> Result<SshTarget<'a>, ToolError> {
    if arguments.shell.is_some() {
        return Err(ToolError::Arguments(format!(
            "{tool}: kind ssh takes host, port, user, auth and optional host_key; shell is for kind pty"
        )));
    }
    let required =
        |field: &str| ToolError::Arguments(format!("{tool}: {field} is required when kind is ssh"));
    let host = arguments.host.as_deref().ok_or_else(|| required("host"))?;
    let port = match arguments.port.as_ref() {
        Some(PortArg::Ssh(port)) => *port,
        Some(PortArg::Serial(_)) => {
            return Err(ToolError::Arguments(format!(
                "{tool}: kind ssh names its TCP port as a number, not a port path"
            )));
        }
        None => return Err(required("port")),
    };
    let user = arguments.user.as_deref().ok_or_else(|| required("user"))?;
    let auth = arguments.auth.as_ref().ok_or_else(|| required("auth"))?;
    Ok(SshTarget {
        host,
        port,
        user,
        auth,
        host_key: arguments.host_key.as_deref(),
    })
}

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod tests;
