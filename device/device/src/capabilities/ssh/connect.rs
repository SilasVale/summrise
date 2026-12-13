//! Opening SSH connections: the shared admission path, the shell channel built on it, and the
//! forwarded channel that reuses an already authenticated connection.

use std::sync::Arc;
use std::time::Duration;

use russh::client::Msg;
use russh::client::{self, Handle};
use russh::keys::PrivateKeyWithHashAlg;

use super::handler::ObservedKey;
use super::known_hosts::KnownHosts;
use super::load_private_key;
use super::session::SshSession;
use super::types::{Auth, SshError};
use super::ClientHandler;

/// How long the whole connect, authentication and shell-open sequence may take.
///
/// russh's `inactivity_timeout` is armed after the handshake, so a peer that completes the
/// handshake and then stalls (a tarpit, an sshd stuck on reverse DNS) would otherwise hang the
/// tool forever. This bound covers every phase, not just the TCP connect.
const CONNECT_TIMEOUT_MS: u64 = 30_000;

/// How long an idle SSH connection is kept before russh reports it dead.
const INACTIVITY_TIMEOUT: Duration = Duration::from_secs(30);

/// How often a keepalive is sent; it must fire before [`INACTIVITY_TIMEOUT`], or a quiet session
/// would be declared dead between probes.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
/// Open an authenticated SSH connection, and nothing more.
///
/// THE OPENING IS SHARED, THE CHANNEL IS NOT. A shell needs one kind of channel and a forward needs
/// another (a `direct-tcpip` channel to a host:port the far sshd dials), but the part that decides
/// whether this connection may exist at all — the target's own refusals, the key file, the pinned
/// host key, the transport's bound, and the authentication — is the same for both. It lives here so
/// a second caller cannot reach the far host with a weaker check.
///
/// `host_key` is the caller's explicit SHA-256 fingerprint; when it is given, the pinning store is
/// not consulted or updated. Otherwise `known_hosts` records the key on first use and insists on
/// it thereafter.
pub async fn open(
    host: &str,
    port: u16,
    user: &str,
    auth: &Auth,
    host_key: Option<&str>,
    known_hosts: &KnownHosts,
) -> Result<Handle<ClientHandler>, SshError> {
    if host.is_empty() {
        return Err(SshError::InvalidTarget {
            message: "the host is empty".to_owned(),
        });
    }
    if user.is_empty() {
        return Err(SshError::InvalidTarget {
            message: "the user is empty".to_owned(),
        });
    }
    if port == 0 {
        return Err(SshError::InvalidTarget {
            message: "the port is 0; an SSH server does not listen there".to_owned(),
        });
    }

    // Load the key before a socket exists: an unreadable path is a configuration error, not a
    // connection attempt. The error deliberately has no path in it.
    let private_key = match auth {
        Auth::Password { .. } => None,
        Auth::Key { path } => {
            if !path.is_absolute() {
                return Err(SshError::Key {
                    message: "the key path is not absolute".to_owned(),
                });
            }
            let key = load_private_key(path).map_err(|message| SshError::Key { message })?;
            Some(PrivateKeyWithHashAlg::new(Arc::new(key), None))
        }
    };

    let config = Arc::new(client::Config {
        inactivity_timeout: Some(INACTIVITY_TIMEOUT),
        keepalive_interval: Some(KEEPALIVE_INTERVAL),
        ..Default::default()
    });
    let observed = ObservedKey::default();
    let handler = ClientHandler {
        host: host.to_owned(),
        port,
        expected: host_key.map(str::to_owned),
        known_hosts: known_hosts.clone(),
        observed: observed.clone(),
    };

    let mut handle: Handle<ClientHandler> = tokio::time::timeout(
        Duration::from_millis(CONNECT_TIMEOUT_MS),
        client::connect(config, (host, port), handler),
    )
    .await
    .map_err(|_| SshError::Connect {
        host: host.to_owned(),
        reason: format!("the connection did not complete within {CONNECT_TIMEOUT_MS} ms"),
    })?
    .map_err(|error| match error {
        // The key check's own refusals are the answer; wrapping them in `Connect` would hide the
        // fingerprints the caller needs to act on.
        SshError::HostKeyMismatch { .. } | SshError::HostKeyStore { .. } => error,
        other => SshError::Connect {
            host: host.to_owned(),
            reason: other.to_string(),
        },
    })?;

    match auth {
        Auth::Password { password } => {
            let answer = handle
                .authenticate_password(user, password)
                .await
                .map_err(|error| SshError::Authentication {
                    host: host.to_owned(),
                    reason: error.to_string(),
                })?;
            if !answer.success() {
                return Err(SshError::Authentication {
                    host: host.to_owned(),
                    reason: "the password was rejected".to_owned(),
                });
            }
        }
        Auth::Key { .. } => {
            let key = private_key.expect("the key was loaded before the connection");
            let answer = handle
                .authenticate_publickey(user, key)
                .await
                .map_err(|error| SshError::Authentication {
                    host: host.to_owned(),
                    reason: error.to_string(),
                })?;
            if !answer.success() {
                return Err(SshError::Authentication {
                    host: host.to_owned(),
                    reason: "the public key was rejected".to_owned(),
                });
            }
        }
    }

    // A completed handshake must have presented a key; without one the key check never ran, and
    // the connection is not something this module can vouch for.
    observed.take().ok_or_else(|| SshError::Channel {
        message: "the server presented no host key".to_owned(),
    })?;

    Ok(handle)
}

/// Open an SSH connection and an interactive shell on it.
///
/// `rows`/`cols` size the remote pseudo-terminal. Every refusal — the target, the key, the host key,
/// the credentials — is [`open`]'s, so this function adds only the shell channel and cannot weaken
/// the check that admitted the connection.
#[allow(clippy::too_many_arguments)] // every one is part of the wire contract
pub async fn connect(
    host: &str,
    port: u16,
    user: &str,
    auth: &Auth,
    rows: u16,
    cols: u16,
    host_key: Option<&str>,
    known_hosts: &KnownHosts,
) -> Result<SshSession, SshError> {
    let handle = open(host, port, user, auth, host_key, known_hosts).await?;
    let channel = handle
        .channel_open_session()
        .await
        .map_err(|error| SshError::Channel {
            message: error.to_string(),
        })?;
    channel
        .request_pty(
            true,
            "xterm-256color",
            u32::from(cols),
            u32::from(rows),
            0,
            0,
            &[],
        )
        .await
        .map_err(|error| SshError::Channel {
            message: error.to_string(),
        })?;
    channel
        .request_shell(true)
        .await
        .map_err(|error| SshError::Channel {
            message: error.to_string(),
        })?;

    let (reader, writer) = channel.split();

    Ok(SshSession {
        host: host.to_owned(),
        port,
        user: user.to_owned(),
        reader: Some(reader),
        writer,
        _handle: handle,
    })
}

/// The stream a forwarded connection carries: one `direct-tcpip` channel, read and written as bytes.
pub type ForwardStream = russh::ChannelStream<Msg>;

/// Open a `direct-tcpip` channel: the far sshd dials `target` for this caller.
///
/// **THIS IS THE CHANNEL THAT MAKES A FORWARD A FORWARD.** `listen` is bound on THIS machine, and
/// the bytes arriving on it travel over an existing authenticated SSH connection to `via`, whose
/// sshd then connects to `target`. The far host therefore never gains a listening port — that is
/// the whole property the design exists for — and the trust on this path is the same host key and
/// the same credentials `open` already checked. Nothing here can bypass them: this function takes
/// the `Handle` [`open`] returned, so a caller cannot reach a channel without having opened one.
///
/// The originator is the client's own peer address when it can be read. A client that has already
/// gone has no peer address, and this then reports loopback with port 0 — a value it INVENTS, said
/// here rather than denied: the far sshd's log then records a placeholder for that connection, which
/// is a fact lost, not a fact claimed.
pub async fn open_forward(
    handle: &Handle<ClientHandler>,
    target: (&str, u16),
    originator: (std::net::IpAddr, u16),
) -> Result<ForwardStream, SshError> {
    let (host, port) = target;
    if host.is_empty() {
        return Err(SshError::InvalidTarget {
            message: "the forward target's host is empty".to_owned(),
        });
    }
    if port == 0 {
        return Err(SshError::InvalidTarget {
            message: format!("the forward target {host}:0 names no port a service listens on"),
        });
    }
    let channel = handle
        .channel_open_direct_tcpip(
            host.to_owned(),
            u32::from(port),
            originator.0.to_string(),
            u32::from(originator.1),
        )
        .await
        .map_err(|error| SshError::Channel {
            // The sentence names the far side, because that is the half that refused: `via`'s sshd
            // could not reach `target`, or its `AllowTcpForwarding` is off.
            message: format!(
                "via refused to open a channel to {host}:{port}: {error} \
                 (the far sshd's AllowTcpForwarding decides this, not this device)"
            ),
        })?;
    Ok(channel.into_stream())
}
