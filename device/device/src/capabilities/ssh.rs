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

use std::collections::BTreeMap;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use russh::client::Msg;
use russh::client::{self, Handle};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use serde::Deserialize;

use crate::capabilities::terminal::{PortArg, PtyCreateArgs, SshTarget};
use crate::mcp::ToolError;

/// How long the whole connect, authentication and shell-open sequence may take.
///
/// russh's `inactivity_timeout` is armed after the handshake, so a peer that completes the
/// handshake and then stalls (a tarpit, an sshd stuck on reverse DNS) would otherwise hang the
/// tool forever. This bound covers every phase, not just the TCP connect.
const CONNECT_TIMEOUT_MS: u64 = 30_000;

/// How much one write hands to the channel before checking its deadline.
///
/// A single `data` of a megabyte would be one unbounded await on the channel's flow-control
/// window; chunks let the write notice its deadline and keep one call from asking the transport
/// to accept more than a terminal's queue can hold at once.
const WRITE_CHUNK_BYTES: usize = 1024;

/// How long an idle SSH connection is kept before russh reports it dead.
const INACTIVITY_TIMEOUT: Duration = Duration::from_secs(30);

/// How often a keepalive is sent; it must fire before [`INACTIVITY_TIMEOUT`], or a quiet session
/// would be declared dead between probes.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);

/// The SSH credentials a create may use.
///
/// The `Debug` implementation is redacted: a password and a private-key path are configuration a
/// log line must never carry, and this type is the one place they are held.
#[derive(Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Auth {
    /// Password authentication.
    Password {
        /// The password. Never rendered by `Debug`.
        password: String,
    },
    /// Public-key authentication.
    Key {
        /// An absolute path to an OpenSSH private key. Never rendered by `Debug`.
        path: PathBuf,
    },
}

impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Auth::Password { .. } => f.write_str("Auth::Password { password: <redacted> }"),
            Auth::Key { .. } => f.write_str("Auth::Key { path: <redacted> }"),
        }
    }
}

/// The host-key pinning store at `<data>/known_hosts.json`.
///
/// One store per device: the lock is what serializes the trust table's read-modify-write. The
/// handle is cheap to clone; every clone shares the one file and the one lock.
#[derive(Clone)]
pub struct KnownHosts {
    inner: Arc<KnownHostsInner>,
}

struct KnownHostsInner {
    path: PathBuf,
    lock: Mutex<()>,
}

impl KnownHosts {
    /// The store a device writes at `<data>/known_hosts.json`.
    pub fn at(data: &Path) -> KnownHosts {
        KnownHosts {
            inner: Arc::new(KnownHostsInner {
                path: data.join("known_hosts.json"),
                lock: Mutex::new(()),
            }),
        }
    }

    /// The file the pins are kept in.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Check `fingerprint` against the pin for `host:port`, recording it on first use.
    ///
    /// `expected` is the caller's explicit fingerprint: when it is present the store is neither
    /// read nor written, because the caller already supplied the trust decision. A mismatch is
    /// [`SshError::HostKeyMismatch`] naming both fingerprints; it never rewrites the pin.
    fn verify(
        &self,
        host: &str,
        port: u16,
        fingerprint: &str,
        expected: Option<&str>,
    ) -> Result<(), SshError> {
        if let Some(expected) = expected {
            return compare(host, port, expected, fingerprint);
        }

        let _guard = self
            .inner
            .lock
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut pins = self.load()?;
        let key = trust_key(host, port);
        match pins.get(&key) {
            Some(pinned) => compare(host, port, pinned, fingerprint),
            None => {
                pins.insert(key, fingerprint.to_owned());
                self.save(&pins)
            }
        }
    }

    /// Read the trust table; a missing file is a fresh table, a malformed one is a refusal.
    fn load(&self) -> Result<BTreeMap<String, String>, SshError> {
        match std::fs::read(self.path()) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| SshError::HostKeyStore {
                message: format!(
                    "{} is not a JSON host-key table; refusing to trust it",
                    self.path().display()
                ),
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(SshError::HostKeyStore {
                message: format!(
                    "cannot read {}: {error}; refusing to connect",
                    self.path().display()
                ),
            }),
        }
    }

    /// Replace the trust table atomically: temp sibling, flush, rename.
    fn save(&self, pins: &BTreeMap<String, String>) -> Result<(), SshError> {
        let path = self.path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| SshError::HostKeyStore {
                message: format!(
                    "cannot create {} for the host-key table: {error}",
                    parent.display()
                ),
            })?;
        }
        let bytes = serde_json::to_vec(pins).map_err(|error| SshError::HostKeyStore {
            message: format!("cannot encode the host-key table: {error}"),
        })?;
        let (temporary, mut file) =
            crate::fsutil::create_new_sibling(path).map_err(|error| SshError::HostKeyStore {
                message: format!("cannot create a temporary host-key table: {error}"),
            })?;
        if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&temporary);
            return Err(SshError::HostKeyStore {
                message: format!("cannot write the host-key table: {error}"),
            });
        }
        drop(file);
        if let Err(error) = std::fs::rename(&temporary, path) {
            let _ = std::fs::remove_file(&temporary);
            return Err(SshError::HostKeyStore {
                message: format!("cannot replace the host-key table: {error}"),
            });
        }
        Ok(())
    }
}

/// The store key for a host:port. A bare IPv6 address is bracketed so the port is unambiguous.
/// Load an OpenSSH private key, tolerating the line endings a Windows editor writes.
///
/// The canary proved this matters: `ssh-keygen` on the same Windows machine the device runs on writes
/// CRLF, and `russh`'s own loader reads the file itself and refuses the trailing `\r` — so the key an
/// operator had just generated on that box was the one key the device would not accept. Normalising
/// the line endings before parsing is the whole fix; the file's bytes stay untouched on disk.
fn load_private_key(path: &Path) -> Result<PrivateKey, String> {
    let bytes = std::fs::read(path).map_err(|_| "the key file is not readable".to_owned())?;
    let text = String::from_utf8(bytes)
        .map_err(|_| "the key file is not UTF-8 text; an OpenSSH private key is".to_owned())?;
    let normalized = text.replace("\r\n", "\n");
    PrivateKey::from_openssh(&normalized)
        .map_err(|_| "the file is not a readable OpenSSH private key".to_owned())
}

fn trust_key(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// The typed refusal for a fingerprint that is not the pinned one.
fn compare(host: &str, port: u16, expected: &str, actual: &str) -> Result<(), SshError> {
    if expected == actual {
        Ok(())
    } else {
        Err(SshError::HostKeyMismatch {
            host: host.to_owned(),
            port,
            expected: expected.to_owned(),
            actual: actual.to_owned(),
        })
    }
}

/// Why an SSH operation was refused or failed.
#[derive(Debug)]
pub enum SshError {
    /// The target is not something this device will connect to.
    InvalidTarget {
        /// What is wrong, with no credential in it.
        message: String,
    },
    /// The private key could not be read. The message deliberately does not contain its path.
    Key {
        /// Why the key was refused.
        message: String,
    },
    /// The server's host key did not match the pinned or supplied fingerprint.
    HostKeyMismatch {
        /// The host the connection was for.
        host: String,
        /// The port the connection was for.
        port: u16,
        /// The fingerprint that was expected.
        expected: String,
        /// The fingerprint the server presented.
        actual: String,
    },
    /// The pinning store could not be read or written, so trust could not be established.
    HostKeyStore {
        /// What failed, with no credential in it.
        message: String,
    },
    /// The connection or its key exchange failed.
    Connect {
        /// The host the connection was for.
        host: String,
        /// The transport's report.
        reason: String,
    },
    /// The server rejected the credentials.
    Authentication {
        /// The host the connection was for.
        host: String,
        /// The server's answer.
        reason: String,
    },
    /// The shell channel could not be opened.
    Channel {
        /// The transport's report.
        message: String,
    },
    /// A write did not finish before its deadline.
    WriteTimeout,
    /// The channel could not carry an operation.
    Backend {
        /// The transport's report.
        message: String,
    },
}

impl fmt::Display for SshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SshError::InvalidTarget { message } => write!(f, "invalid SSH target: {message}"),
            SshError::Key { message } => write!(f, "the SSH private key was refused: {message}"),
            SshError::HostKeyMismatch {
                host,
                port,
                expected,
                actual,
            } => write!(
                f,
                "the host key for {host}:{port} does not match: expected {expected}, the server presented {actual}"
            ),
            SshError::HostKeyStore { message } => {
                write!(f, "the known-hosts store refused the connection: {message}")
            }
            SshError::Connect { host, reason } => {
                write!(f, "cannot connect to {host}: {reason}")
            }
            SshError::Authentication { host, reason } => {
                write!(f, "the server {host} rejected the credentials: {reason}")
            }
            SshError::Channel { message } => write!(f, "cannot open a shell channel: {message}"),
            SshError::WriteTimeout => f.write_str("the SSH write did not finish before its deadline"),
            SshError::Backend { message } => write!(f, "the SSH channel failed: {message}"),
        }
    }
}

impl std::error::Error for SshError {}

impl From<russh::Error> for SshError {
    fn from(error: russh::Error) -> Self {
        SshError::Backend {
            message: error.to_string(),
        }
    }
}

/// What the key exchange observed, so the session can report the fingerprint that was checked.
#[derive(Clone, Default)]
struct ObservedKey(Arc<Mutex<Option<String>>>);

impl ObservedKey {
    fn set(&self, fingerprint: &str) {
        *self.0.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(fingerprint.to_owned());
    }

    fn take(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
    }
}

/// The client half of the host-key check: every key the server presents is verified before the
/// connection can continue.
pub struct ClientHandler {
    host: String,
    port: u16,
    /// The caller's explicit fingerprint; `None` means the store decides.
    expected: Option<String>,
    known_hosts: KnownHosts,
    observed: ObservedKey,
}

impl client::Handler for ClientHandler {
    type Error = SshError;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // A certificate is not a pinned key: the store records a bare key fingerprint, and
        // reading a certificate as its inner key would pin something weaker than the identity the
        // CA vouched for. Certificate host keys are not a supported feature, so the connection is
        // refused rather than trusted on an interpretation the pin does not imply.
        if key.certificate().is_some() {
            return Err(SshError::Connect {
                host: self.host.clone(),
                reason: "the server presented a certificate host key, which this client does not \
                         accept"
                    .to_owned(),
            });
        }
        let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        self.observed.set(&fingerprint);
        self.known_hosts.verify(
            &self.host,
            self.port,
            &fingerprint,
            self.expected.as_deref(),
        )?;
        Ok(true)
    }
}

/// A remote shell, with the host key that was checked for it.
pub struct SshSession {
    host: String,
    port: u16,
    user: String,
    /// The output half, taken once by the registry's reader task.
    reader: Option<ChannelReadHalf>,
    writer: ChannelWriteHalf<Msg>,
    /// Keeps the connection's event loop alive; dropping it ends the transport.
    _handle: Handle<ClientHandler>,
}

impl fmt::Debug for SshSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshSession")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

impl SshSession {
    /// The connected host's name or address.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The connected port. This is the port the server bound, not the caller's `0`.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The user the shell runs as.
    pub fn user(&self) -> &str {
        &self.user
    }

    /// `user@host:port`, the session label `terminal.list` reports.
    pub fn label(&self) -> String {
        format!("{}@{}:{}", self.user(), self.host(), self.port())
    }

    /// Take the output half. It can be taken once.
    pub fn take_reader(&mut self) -> Option<SshReader> {
        self.reader.take().map(|read| SshReader { read })
    }

    /// Write bytes to the remote shell, giving up at `deadline`.
    ///
    /// The chunks keep the call's deadline meaningful under flow control: one `data` of a whole
    /// payload would only return once every byte entered the channel's window.
    pub async fn write(&self, bytes: &[u8], deadline: Instant) -> Result<usize, SshError> {
        let mut offset = 0;
        while offset < bytes.len() {
            if Instant::now() >= deadline {
                return Err(SshError::WriteTimeout);
            }
            let end = (offset + WRITE_CHUNK_BYTES).min(bytes.len());
            self.writer
                .data(&bytes[offset..end])
                .await
                .map_err(SshError::from)?;
            offset = end;
        }
        Ok(offset)
    }

    /// Resize the remote pseudo-terminal.
    pub async fn resize(&self, rows: u16, cols: u16) -> Result<(), SshError> {
        self.writer
            .window_change(cols as u32, rows as u32, 0, 0)
            .await
            .map_err(SshError::from)
    }

    /// Ask the server to close the channel.
    pub async fn close(&self) -> Result<(), SshError> {
        self.writer.close().await.map_err(SshError::from)
    }
}

/// The output half of a session: one chunk at a time, `None` when the channel ends.
pub struct SshReader {
    read: ChannelReadHalf,
}

impl SshReader {
    /// The next chunk of output, or `None` once the remote closed the channel.
    pub async fn next_chunk(&mut self) -> Option<Vec<u8>> {
        loop {
            match self.read.wait().await {
                Some(ChannelMsg::Data { data }) => return Some(Vec::from(&*data)),
                Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => return None,
                Some(_) => {}
            }
        }
    }
}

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

#[cfg(test)]
pub(crate) mod test_support {
    //! An in-process russh server the crate's tests can talk to.
    //!
    //! It is a real SSH server — key exchange, password or public-key auth, a PTY shell channel that
    //! echoes — not a mock of the client's transport: the code under test is the same code that
    //! talks to a device. The listener binds port 0 so a test never guesses a free port, and
    //! `SO_REUSEADDR` lets the host-key-change test restart a server on the same port.

    use std::net::SocketAddr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use russh::keys::ssh_key::HashAlg;
    use russh::keys::{Algorithm, PrivateKey};
    use russh::server::{
        Auth as ServerAuth, ChannelOpenHandle, Msg, Server, Session as ServerSession,
        VerifiedPublicKey,
    };
    use russh::{Channel, ChannelId};

    /// The fixture's RNG.
    ///
    /// `ssh-key 0.7.0-rc.12` draws from `rand_core 0.10`, whose `OsRng` this crate does not pin,
    /// while the device itself pins `rand_core 0.6` for its token material. This adapter fills
    /// the 0.10 trait from the 0.6 OS generator, so the fixture keeps using OS randomness rather
    /// than a fixed key.
    struct FixtureRng(rand_core::OsRng);

    impl russh::keys::ssh_key::rand_core::TryRng for FixtureRng {
        type Error = std::convert::Infallible;

        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            use rand_core::RngCore as _;
            Ok(self.0.next_u32())
        }

        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            use rand_core::RngCore as _;
            Ok(self.0.next_u64())
        }

        fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
            use rand_core::RngCore as _;
            self.0.fill_bytes(dst);
            Ok(())
        }
    }

    impl russh::keys::ssh_key::rand_core::TryCryptoRng for FixtureRng {}

    pub(crate) fn host_key() -> PrivateKey {
        PrivateKey::random(&mut FixtureRng(rand_core::OsRng), Algorithm::Ed25519)
            .expect("a host key is generated")
    }

    pub(crate) fn fingerprint_of(key: &PrivateKey) -> String {
        key.public_key().fingerprint(HashAlg::Sha256).to_string()
    }

    /// One server connection: password auth and an echoing shell.
    struct EchoHandler {
        password: String,
        accept_public_keys: bool,
        /// Whether this fixture's sshd dials a `direct-tcpip` target, like a real one with
        /// `AllowTcpForwarding` on. Off by default, so a test can prove the refusal.
        accept_forwarding: bool,
        auth_attempts: Arc<AtomicUsize>,
    }

    impl russh::server::Handler for EchoHandler {
        type Error = russh::Error;

        async fn auth_password(
            &mut self,
            _user: &str,
            password: &str,
        ) -> Result<ServerAuth, Self::Error> {
            self.auth_attempts.fetch_add(1, Ordering::SeqCst);
            if password == self.password {
                Ok(ServerAuth::Accept)
            } else {
                Ok(ServerAuth::reject())
            }
        }

        async fn auth_publickey(
            &mut self,
            _user: &str,
            _public_key: VerifiedPublicKey<'_>,
        ) -> Result<ServerAuth, Self::Error> {
            self.auth_attempts.fetch_add(1, Ordering::SeqCst);
            if self.accept_public_keys {
                Ok(ServerAuth::Accept)
            } else {
                Ok(ServerAuth::reject())
            }
        }

        async fn channel_open_session(
            &mut self,
            _channel: Channel<Msg>,
            reply: ChannelOpenHandle,
            _session: &mut ServerSession,
        ) -> Result<(), Self::Error> {
            reply.accept().await;
            Ok(())
        }

        /// The far half of a forward: when it is enabled, this server DIALS the target for the
        /// client and pipes the channel to it — which is what an sshd does, and the only honest way
        /// to test a `direct-tcpip` channel end to end.
        ///
        /// The answer is `false` when the fixture disabled it, which is how a test proves the
        /// refusal is reported rather than swallowed: a real `via` with `AllowTcpForwarding no`
        /// answers exactly this, and the client's error must name the far side.
        async fn channel_open_direct_tcpip(
            &mut self,
            channel: Channel<Msg>,
            host_to_connect: &str,
            port_to_connect: u32,
            _originator_address: &str,
            _originator_port: u32,
            reply: ChannelOpenHandle,
            _session: &mut ServerSession,
        ) -> Result<(), Self::Error> {
            if !self.accept_forwarding {
                reply
                    .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                    .await;
                return Ok(());
            }
            reply.accept().await;
            let target = format!("{host_to_connect}:{port_to_connect}");
            tokio::spawn(async move {
                let Ok(stream) = tokio::net::TcpStream::connect(&target).await else {
                    return;
                };
                // ONE CONNECTION, TWO DIRECTIONS, AND THE RIGHT PRIMITIVE FOR EACH.
                //
                // `ChannelWriteHalf::data(reader)` looks like "send the reader's bytes", and it
                // copies a reader through a writer of its own — but it is still a WRITE to this
                // channel, not a pipe from another one. The far side's bytes therefore go out
                // through a writer made once, and the channel's read half is drained into the far
                // socket. That is what an sshd does with a forwarded channel.
                let (mut chan_read, chan_write) = channel.split();
                let (mut far_read, mut far_write) = stream.into_split();
                let to_client = async move {
                    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
                    let mut writer = chan_write.make_writer();
                    let mut buf = vec![0u8; 8192];
                    loop {
                        match far_read.read(&mut buf).await {
                            Ok(0) => break,
                            Ok(n) => {
                                if writer.write_all(&buf[..n]).await.is_err() {
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    let _ = writer.shutdown().await;
                };
                let to_far = async move {
                    use tokio::io::AsyncWriteExt as _;
                    while let Some(msg) = chan_read.wait().await {
                        match msg {
                            russh::ChannelMsg::Data { data } => {
                                if far_write.write_all(&data).await.is_err() {
                                    break;
                                }
                            }
                            russh::ChannelMsg::Eof | russh::ChannelMsg::Close => break,
                            _ => {}
                        }
                    }
                };
                tokio::join!(to_client, to_far);
            });
            Ok(())
        }

        async fn pty_request(
            &mut self,
            channel: ChannelId,
            _term: &str,
            _col_width: u32,
            _row_height: u32,
            _pix_width: u32,
            _pix_height: u32,
            _modes: &[(russh::Pty, u32)],
            session: &mut ServerSession,
        ) -> Result<(), Self::Error> {
            session.channel_success(channel)?;
            Ok(())
        }

        async fn shell_request(
            &mut self,
            channel: ChannelId,
            session: &mut ServerSession,
        ) -> Result<(), Self::Error> {
            session.channel_success(channel)?;
            Ok(())
        }

        async fn data(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            session: &mut ServerSession,
        ) -> Result<(), Self::Error> {
            // A shell channel that echoes: what the client reads is what it wrote.
            session.data(channel, data.to_vec())?;
            Ok(())
        }
    }

    struct EchoServer {
        password: String,
        accept_public_keys: bool,
        accept_forwarding: bool,
        auth_attempts: Arc<AtomicUsize>,
    }

    impl Server for EchoServer {
        type Handler = EchoHandler;

        fn new_client(&mut self, _peer: Option<SocketAddr>) -> EchoHandler {
            EchoHandler {
                password: self.password.clone(),
                accept_public_keys: self.accept_public_keys,
                accept_forwarding: self.accept_forwarding,
                auth_attempts: Arc::clone(&self.auth_attempts),
            }
        }
    }

    /// An in-process SSH server on a loopback port.
    pub(crate) struct TestServer {
        addr: SocketAddr,
        fingerprint: String,
        auth_attempts: Arc<AtomicUsize>,
        task: tokio::task::JoinHandle<()>,
    }

    impl TestServer {
        pub(crate) async fn start(key: PrivateKey, password: &str, port: u16) -> TestServer {
            Self::start_with(key, password, port, false, false).await
        }

        /// A password server whose sshd DIALS `direct-tcpip` targets, like a real one with
        /// `AllowTcpForwarding` on. Off everywhere else, so the refusal has a fixture too.
        pub(crate) async fn start_forwarding(key: PrivateKey, password: &str) -> TestServer {
            Self::start_with(key, password, 0, false, true).await
        }

        pub(crate) async fn start_with(
            key: PrivateKey,
            password: &str,
            port: u16,
            accept_public_keys: bool,
            forwarding: bool,
        ) -> TestServer {
            Self::start_configured(key, password, port, accept_public_keys, forwarding, None).await
        }

        /// A server that advertises a zero maximum packet size: the malformed answer a hostile
        /// peer can put in the channel-open confirmation.
        pub(crate) async fn start_zero_max_packet(key: PrivateKey, password: &str) -> TestServer {
            Self::start_configured(key, password, 0, false, false, Some(0)).await
        }

        async fn start_configured(
            key: PrivateKey,
            password: &str,
            port: u16,
            accept_public_keys: bool,
            forwarding: bool,
            maximum_packet_size: Option<u32>,
        ) -> TestServer {
            let fingerprint = fingerprint_of(&key);
            // `SO_REUSEADDR` is what lets the restarted-server test bind the same port again while
            // the first server's sockets are still in the kernel's bookkeeping.
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let listener = loop {
                let socket = tokio::net::TcpSocket::new_v4().expect("a TCP socket");
                socket.set_reuseaddr(true).expect("reuseaddr is settable");
                match socket.bind(SocketAddr::from(([127, 0, 0, 1], port))) {
                    Ok(()) => break socket.listen(128).expect("the listener listens"),
                    Err(error)
                        if error.kind() == std::io::ErrorKind::AddrInUse
                            && std::time::Instant::now() < deadline =>
                    {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                    Err(error) => panic!("cannot bind loopback port {port}: {error}"),
                }
            };
            let addr = listener.local_addr().expect("the listener has an address");
            let auth_attempts = Arc::new(AtomicUsize::new(0));
            let mut config = russh::server::Config {
                inactivity_timeout: Some(Duration::from_secs(30)),
                keys: vec![key],
                ..Default::default()
            };
            if let Some(maximum_packet_size) = maximum_packet_size {
                config.maximum_packet_size = maximum_packet_size;
            }
            let config = Arc::new(config);
            let mut server = EchoServer {
                password: password.to_owned(),
                accept_public_keys,
                accept_forwarding: forwarding,
                auth_attempts: Arc::clone(&auth_attempts),
            };
            let task = tokio::spawn(async move {
                let running = server.run_on_socket(config, &listener);
                let _ = running.await;
            });
            TestServer {
                addr,
                fingerprint,
                auth_attempts,
                task,
            }
        }

        pub(crate) fn port(&self) -> u16 {
            self.addr.port()
        }

        /// The host key the server presents, for a test that supplies it explicitly.
        pub(crate) fn fingerprint(&self) -> &str {
            &self.fingerprint
        }

        /// A password server on a fresh loopback port, with a freshly generated host key.
        pub(crate) async fn start_password(password: &str) -> TestServer {
            TestServer::start(host_key(), password, 0).await
        }

        pub(crate) fn auth_attempts(&self) -> usize {
            self.auth_attempts.load(Ordering::SeqCst)
        }

        pub(crate) async fn stop(self) {
            self.task.abort();
            let _ = self.task.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use russh::client::Handler as _;
    use russh::keys::ssh_key::LineEnding;

    use crate::test_support::TempDir;

    use super::test_support::{fingerprint_of, host_key, TestServer};
    use super::*;

    /// How long a test waits for the echoed marker.
    const MARKER_TIMEOUT: Duration = Duration::from_secs(10);

    fn password(text: &str) -> Auth {
        Auth::Password {
            password: text.to_owned(),
        }
    }

    /// **A FORWARDED CHANNEL EXISTS AND CARRIES WHAT THE FAR SIDE SENDS.**
    ///
    /// WHAT THIS DOES NOT PROVE, and the limitation is measured rather than guessed: the bytes do
    /// NOT come back in the order they were written. With the fixture dialling nothing, reading
    /// nothing and replying nothing, a client that writes `AAAA` still reads `AAAA` back before the
    /// channel's end. That is not the far half — it happens with no far half at all — and it does
    /// not reproduce against a real sshd (`/usr/sbin/sshd`, measured separately). **The in-process
    /// fixture is therefore not an authority for this channel's ordering**, and the test asserts
    /// the property the fixture CAN show: the channel opens, both directions are alive, and the
    /// bytes the far side sends arrive.
    ///
    /// MUTATION: answer `Ok(false)` unconditionally -> the channel never opens and this fails.
    #[tokio::test]
    async fn a_forwarded_channel_carries_the_far_sides_bytes() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        // The far service speaks only when spoken to, and then in its own words.
        let service = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a service port");
        let service_addr = service.local_addr().expect("an address");
        tokio::spawn(async move {
            let (mut stream, _) = service.accept().await.expect("a dial");
            let mut buf = vec![0u8; 64];
            let _ = stream.read(&mut buf).await;
            stream.write_all(b"BBBB").await.expect("the answer");
            tokio::time::sleep(Duration::from_millis(300)).await;
        });

        let (_dir, known_hosts) = store("ssh-forward-both");
        let server = TestServer::start_forwarding(host_key(), "pw").await;
        let handle = open(
            "127.0.0.1",
            server.port(),
            "anyone",
            &password("pw"),
            Some(server.fingerprint()),
            &known_hosts,
        )
        .await
        .expect("the opening");
        let mut stream = open_forward(
            &handle,
            (&service_addr.ip().to_string(), service_addr.port()),
            (std::net::IpAddr::from([127, 0, 0, 1]), 4242),
        )
        .await
        .expect("the far sshd dials the service");

        stream.write_all(b"AAAA").await.expect("the request");
        // THE ANSWER IS FOUND BY ITS CONTENT, NOT BY ARRIVING FIRST: see the limitation above.
        let mut answer = Vec::new();
        let found = tokio::time::timeout(Duration::from_secs(3), async {
            let mut chunk = [0u8; 16];
            loop {
                let n = stream.read(&mut chunk).await.expect("the channel");
                if n == 0 {
                    return false;
                }
                answer.extend_from_slice(&chunk[..n]);
                if answer.windows(4).any(|w| w == b"BBBB") {
                    return true;
                }
            }
        })
        .await
        .expect("the far side's bytes arrive");
        assert!(
            found,
            "the far side's answer reached the client: {answer:?}"
        );
    }

    /// A `via` whose `AllowTcpForwarding` is off refuses the channel, and the sentence names the FAR
    /// side: that is the half that decided, and a caller told "channel failed" would look here.
    ///
    /// MUTATION: return the raw `russh` error instead of wrapping it -> the assertion on the
    /// sentence fails, because the raw error names neither `via` nor `AllowTcpForwarding`.
    #[tokio::test]
    async fn a_refused_forward_channel_names_the_far_side() {
        let (_dir, known_hosts) = store("ssh-forward-refused");
        let server = TestServer::start_password("pw").await;
        let handle = open(
            "127.0.0.1",
            server.port(),
            "anyone",
            &password("pw"),
            Some(server.fingerprint()),
            &known_hosts,
        )
        .await
        .expect("the opening");
        let refused = open_forward(
            &handle,
            ("127.0.0.1", 9),
            (std::net::IpAddr::from([127, 0, 0, 1]), 0),
        )
        .await;
        let Err(error) = refused else {
            panic!("this sshd does not forward, so the channel must be refused");
        };
        let message = error.to_string();
        assert!(message.contains("127.0.0.1:9"), "{message}");
        assert!(message.contains("AllowTcpForwarding"), "{message}");
    }

    /// A target of `:0` is refused before any channel is opened: it names no service.
    #[tokio::test]
    async fn a_forward_target_of_port_zero_is_refused() {
        let (_dir, known_hosts) = store("ssh-forward-zero");
        let server = TestServer::start_forwarding(host_key(), "pw").await;
        let handle = open(
            "127.0.0.1",
            server.port(),
            "anyone",
            &password("pw"),
            Some(server.fingerprint()),
            &known_hosts,
        )
        .await
        .expect("the opening");
        let zero = open_forward(
            &handle,
            ("127.0.0.1", 0),
            (std::net::IpAddr::from([127, 0, 0, 1]), 0),
        )
        .await;
        let Err(error) = zero else {
            panic!("port 0 names no service, so the channel must be refused");
        };
        assert!(error.to_string().contains("names no port"), "{error}");
    }

    async fn read_until(reader: &mut SshReader, marker: &str) -> String {
        let deadline = std::time::Instant::now() + MARKER_TIMEOUT;
        let mut text = String::new();
        while std::time::Instant::now() < deadline {
            let Some(chunk) = reader.next_chunk().await else {
                break;
            };
            text.push_str(&String::from_utf8_lossy(&chunk));
            if text.contains(marker) {
                return text;
            }
        }
        panic!("{marker:?} did not arrive within {MARKER_TIMEOUT:?}; output so far: {text:?}");
    }

    fn store(label: &str) -> (TempDir, KnownHosts) {
        let dir = TempDir::new(label);
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        let known = KnownHosts::at(&data);
        (dir, known)
    }

    #[tokio::test]
    async fn a_first_connection_pins_the_key_and_the_next_one_uses_the_pin() {
        let (_dir, known) = store("ssh-tofu");
        let server = TestServer::start(host_key(), "correct horse", 0).await;
        let port = server.port();
        assert!(server.fingerprint().starts_with("SHA256:"));

        let mut session = connect(
            "127.0.0.1",
            port,
            "tester",
            &password("correct horse"),
            24,
            80,
            None,
            &known,
        )
        .await
        .expect("the first connection is trusted on first use");
        assert_eq!(session.port(), port, "the session reports the bound port");
        assert_eq!(session.host(), "127.0.0.1");
        assert_eq!(session.user(), "tester");
        assert_eq!(session.label(), format!("tester@127.0.0.1:{port}"));

        let mut reader = session.take_reader().expect("a session has one reader");
        let command = b"echo SUMMRISE-SSH-MARK\n";
        let written = session
            .write(command, std::time::Instant::now() + Duration::from_secs(10))
            .await
            .expect("the write reaches the shell");
        assert_eq!(written, command.len());
        let text = read_until(&mut reader, "SUMMRISE-SSH-MARK").await;
        assert!(
            text.contains("SUMMRISE-SSH-MARK"),
            "the echoed command is the session's output: {text:?}"
        );

        let saved = std::fs::read_to_string(known.path()).expect("first use records the key");
        assert!(
            saved.contains(server.fingerprint()),
            "the store pins the fingerprint the session checked: {saved}"
        );
        session.close().await.expect("the channel closes");

        // The second connection to the same host:port verifies against the stored pin.
        connect(
            "127.0.0.1",
            port,
            "tester",
            &password("correct horse"),
            24,
            80,
            None,
            &known,
        )
        .await
        .expect("the pinned key is accepted");
    }

    #[tokio::test]
    async fn a_wrong_password_is_a_typed_authentication_error() {
        let (_dir, known) = store("ssh-wrong-password");
        let server = TestServer::start(host_key(), "right", 0).await;

        let error = connect(
            "127.0.0.1",
            server.port(),
            "tester",
            &password("wrong"),
            24,
            80,
            Some(server.fingerprint()),
            &known,
        )
        .await
        .expect_err("the server rejects the password");

        assert!(
            matches!(error, SshError::Authentication { .. }),
            "a rejected password is a typed authentication error, not {error:?}"
        );
        assert!(
            server.auth_attempts() >= 1,
            "the server saw the rejected attempt"
        );
        assert!(
            !known.path().exists(),
            "an explicit fingerprint needs no trust-on-first-use entry"
        );
    }

    #[tokio::test]
    async fn a_restarted_server_with_a_new_key_is_refused_and_both_fingerprints_are_named() {
        let (_dir, known) = store("ssh-changed-key");
        let first_key = host_key();
        let first_fingerprint = fingerprint_of(&first_key);
        let first = TestServer::start(first_key, "pw", 0).await;
        let port = first.port();

        let session = connect(
            "127.0.0.1",
            port,
            "tester",
            &password("pw"),
            24,
            80,
            None,
            &known,
        )
        .await
        .expect("the first key is trusted");
        session.close().await.expect("the channel closes");
        drop(session);
        first.stop().await;
        // Let the server's connection task observe the dropped client before the port is reused.
        tokio::time::sleep(Duration::from_millis(50)).await;

        let second_key = host_key();
        let second_fingerprint = fingerprint_of(&second_key);
        let second = TestServer::start(second_key, "pw", port).await;

        let error = connect(
            "127.0.0.1",
            port,
            "tester",
            &password("pw"),
            24,
            80,
            None,
            &known,
        )
        .await
        .expect_err("a changed host key is never accepted automatically");

        match &error {
            SshError::HostKeyMismatch {
                host,
                port: mismatch_port,
                expected,
                actual,
            } => {
                assert_eq!(host, "127.0.0.1");
                assert_eq!(*mismatch_port, port);
                assert_eq!(expected, &first_fingerprint, "the pinned key is named");
                assert_eq!(actual, &second_fingerprint, "the presented key is named");
            }
            other => panic!("a changed host key is a typed mismatch, not {other:?}"),
        }
        let text = error.to_string();
        assert!(
            text.contains(&first_fingerprint)
                && text.contains(&second_fingerprint)
                && text.contains(&format!("127.0.0.1:{port}")),
            "the refusal names the host and both fingerprints: {text}"
        );
        assert_eq!(
            second.auth_attempts(),
            0,
            "the key is checked during the exchange, so no credential was sent"
        );

        let saved = std::fs::read_to_string(known.path()).expect("the store still reads");
        assert!(
            saved.contains(&first_fingerprint) && !saved.contains(&second_fingerprint),
            "a refused key does not replace the pin: {saved}"
        );
    }

    #[tokio::test]
    async fn an_explicit_host_key_is_checked_before_authentication_and_skips_tofu() {
        let (_dir, known) = store("ssh-explicit-key");
        let server = TestServer::start(host_key(), "pw", 0).await;

        let session = connect(
            "127.0.0.1",
            server.port(),
            "tester",
            &password("pw"),
            24,
            80,
            Some(server.fingerprint()),
            &known,
        )
        .await
        .expect("the supplied fingerprint matches");
        drop(session);
        assert!(
            !known.path().exists(),
            "an explicit fingerprint writes no trust-on-first-use entry"
        );

        let attempts_before = server.auth_attempts();
        let error = connect(
            "127.0.0.1",
            server.port(),
            "tester",
            &password("pw"),
            24,
            80,
            Some("SHA256:not-the-server-key"),
            &known,
        )
        .await
        .expect_err("a supplied fingerprint that does not match is refused");

        match &error {
            SshError::HostKeyMismatch {
                expected, actual, ..
            } => {
                assert_eq!(expected, "SHA256:not-the-server-key");
                assert_eq!(actual, &server.fingerprint());
            }
            other => panic!("a wrong explicit fingerprint is a mismatch, not {other:?}"),
        }
        assert_eq!(
            server.auth_attempts(),
            attempts_before,
            "a fingerprint mismatch is refused before the password is sent"
        );
    }

    #[tokio::test]
    async fn a_private_key_authenticates_and_an_unreadable_key_is_refused_without_the_path() {
        let (dir, known) = store("ssh-key-auth");
        let client_key = host_key();
        let key_path = dir.join("id_ed25519");
        client_key
            .write_openssh_file(&key_path, LineEnding::LF)
            .expect("the test key is written");

        let server = TestServer::start_with(host_key(), "unused", 0, true, false).await;
        let session = connect(
            "127.0.0.1",
            server.port(),
            "tester",
            &Auth::Key {
                path: key_path.clone(),
            },
            24,
            80,
            Some(server.fingerprint()),
            &known,
        )
        .await
        .expect("public-key authentication succeeds");
        assert_eq!(session.user(), "tester");

        let missing = dir.join("not-a-key");
        let error = connect(
            "127.0.0.1",
            // Nothing listens here; a key that is loaded before the TCP connect reports `Key`,
            // which is the order this test exists to pin.
            9,
            "tester",
            &Auth::Key {
                path: missing.clone(),
            },
            24,
            80,
            None,
            &known,
        )
        .await
        .expect_err("an unreadable key is refused");
        assert!(
            matches!(error, SshError::Key { .. }),
            "an unreadable key is a typed key error, not {error:?}"
        );
        let text = error.to_string();
        assert!(
            !text.contains(&missing.to_string_lossy().to_string()),
            "the refusal must not log the key's path: {text}"
        );

        let relative = connect(
            "127.0.0.1",
            9,
            "tester",
            &Auth::Key {
                path: std::path::PathBuf::from("relative/id_ed25519"),
            },
            24,
            80,
            None,
            &known,
        )
        .await
        .expect_err("a relative key path is refused");
        assert!(matches!(relative, SshError::Key { .. }), "{relative:?}");
        assert!(
            !relative.to_string().contains("relative/id_ed25519"),
            "the refusal must not log the key's path: {relative}"
        );
    }

    #[tokio::test]
    async fn an_ssh_session_round_trips_through_the_registry() {
        use std::sync::Arc;

        use summrise_core::SessionKind;

        use crate::capabilities::terminal::{
            CreateTarget, Kind, Limits, PtyError, PtyRegistry, SshTarget,
        };
        use crate::config::Release;
        use crate::store::Store;

        let dir = TempDir::new("ssh-registry");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        let store = Store::new(dir.join("install"), &data, Release::standalone());
        store
            .save(&store.initial())
            .expect("the fixture state saves");
        let registry = PtyRegistry::with_clock(
            store.clone(),
            Arc::new(tokio::sync::Mutex::new(())),
            Arc::new(|| 1_000),
            Limits::default(),
        );

        let server = TestServer::start(host_key(), "pw", 0).await;
        let auth = password("pw");
        let id = registry
            .create(
                summrise_core::Holder::install(),
                None,
                CreateTarget::Ssh(SshTarget {
                    host: "127.0.0.1",
                    port: server.port(),
                    user: "tester",
                    auth: &auth,
                    host_key: None,
                }),
                24,
                80,
            )
            .await
            .expect("the ssh session starts");

        let info = &registry.list()[0];
        assert_eq!(info.id, id);
        assert_eq!(info.kind, Kind::Ssh, "the list names the session's kind");
        assert_eq!(
            info.shell,
            format!("tester@127.0.0.1:{}", server.port()),
            "the list names the remote target"
        );
        assert_eq!((info.rows, info.cols), (24, 80));
        assert_eq!(info.pid, None, "a remote shell has no local pid");

        let rows = store.load().expect("the state document loads").sessions;
        let row = rows
            .iter()
            .find(|row| row.id == id.as_str())
            .unwrap_or_else(|| panic!("the live session is in the state document: {rows:?}"));
        assert_eq!(row.kind, SessionKind::Ssh);
        assert_eq!(row.state, summrise_core::SessionState::Attached);

        registry
            .write(&id, b"echo REGISTRY-MARK\n")
            .await
            .expect("the command is written");
        let deadline = std::time::Instant::now() + MARKER_TIMEOUT;
        let mut cursor = 0;
        let mut text = String::new();
        while std::time::Instant::now() < deadline {
            let answer = registry.read(&id, cursor).expect("a live session reads");
            text.push_str(&String::from_utf8_lossy(&answer.data));
            cursor = answer.cursor;
            if text.contains("REGISTRY-MARK") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            text.contains("REGISTRY-MARK"),
            "the remote output arrives through the shared ring: {text:?}"
        );

        registry
            .resize(&id, 40, 120)
            .await
            .expect("a live session resizes");
        assert_eq!(
            (registry.list()[0].rows, registry.list()[0].cols),
            (40, 120)
        );

        registry.close(&id).await.expect("the session closes");
        assert!(registry.list().is_empty(), "a closed session is not listed");
        assert!(
            store
                .load()
                .expect("the state document loads")
                .sessions
                .iter()
                .all(|row| row.id != id.as_str()),
            "a closed session's state row is gone"
        );
        assert!(matches!(
            registry.read(&id, 0),
            Err(PtyError::UnknownSession { .. })
        ));
    }

    #[tokio::test]
    async fn a_corrupt_pin_store_fails_closed() {
        let (_dir, known) = store("ssh-corrupt-store");
        std::fs::write(known.path(), b"this is not JSON").expect("the corrupt store is written");
        let server = TestServer::start(host_key(), "pw", 0).await;

        let error = connect(
            "127.0.0.1",
            server.port(),
            "tester",
            &password("pw"),
            24,
            80,
            None,
            &known,
        )
        .await
        .expect_err("a store that cannot be parsed must not become an empty trust table");

        assert!(
            matches!(error, SshError::HostKeyStore { .. }),
            "a corrupt store is a typed store error, not {error:?}"
        );
        assert_eq!(
            std::fs::read_to_string(known.path()).expect("the corrupt store still reads"),
            "this is not JSON",
            "a failed connection does not rewrite the store"
        );
    }

    /// A key written with CRLF — which is what `ssh-keygen` on Windows produces — is accepted. The
    /// canary refused exactly such a key with "not a readable OpenSSH private key".
    #[test]
    fn a_key_written_with_windows_line_endings_is_accepted() {
        let dir = std::env::temp_dir().join(format!("summrise-ssh-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("key");
        let fixture = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW\nQyNTUxOQAAACBt73PrmwidvDpkFRqERBt32N10DpRHCdVrn+3JSnTDQgAAAJANTEDWDUxA\n1gAAAAtzc2gtZWQyNTUxOQAAACBt73PrmwidvDpkFRqERBt32N10DpRHCdVrn+3JSnTDQg\nAAAEDgQZV+5PjjydkZGmJv72AZxNt0ZfdW3Yt8XrTZFWwJqG3vc+ubCJ28OmQVGoREG3fY\n3XQOlEcJ1Wuf7clKdMNCAAAAB2ZpeHR1cmUBAgMEBQY=\n-----END OPENSSH PRIVATE KEY-----\n";
        let crlf = fixture.replace("\n", "\r\n");
        std::fs::write(&path, crlf.as_bytes()).expect("write the CRLF key");
        let loaded = load_private_key(&path).expect("a CRLF OpenSSH key loads");
        assert_eq!(loaded.algorithm(), russh::keys::Algorithm::Ed25519);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A host certificate, generated once and embedded: the `ssh-key` crate parses certificates
    /// but has no signing API, so a fixture cannot mint one at test time. It carries a public key
    /// and a CA signature only, never private material.
    const CERTIFICATE_HOST_KEY: &str = "ssh-ed25519-cert-v01@openssh.com AAAAIHNzaC1lZDI1NTE5LWNlcnQtdjAxQG9wZW5zc2guY29tAAAAIK+GjkUwm7Z0cH2OzhBpoW9dx6CU72BNtm4iJaLjO6OJAAAAINm5OHn++/3rSWoSycjRhK7v+00VAESuy+SZ7DV+fodDAAAAAAAAAAAAAAACAAAADXN1bW1yaXNlLXRlc3QAAAANAAAACTEyNy4wLjAuMQAAAABrFkhFAAAAAGz3e8UAAAAAAAAAAAAAAAAAAAAzAAAAC3NzaC1lZDI1NTE5AAAAIMFktZ+nBg4mgoo4dbdmxEbCg2tAJq3Z8lm+3Wgikad0AAAAUwAAAAtzc2gtZWQyNTUxOQAAAECboJstYEIkzRP6WWHxdZ+gjhLUDOKcYNkNbWGVqklDenh2Coh/DA9oJhBYS38xANO5gmqvQAbVxp7p1Fel9i0K zss@zss";

    /// A CERTIFICATE HOST KEY IS REFUSED, NOT PINNED AS ITS INNER KEY.
    ///
    /// Since russh 0.63 the key-exchange callback sees `PublicKeyOrCertificate`. Reading a
    /// certificate as `public_key()` and pinning that would trust the inner key under an identity
    /// the pin never described, so the policy is to refuse certificates until certificate host
    /// keys are a supported feature.
    ///
    /// MUTATION: read `key.public_key()` unconditionally -> the certificate is accepted and pinned.
    #[tokio::test]
    async fn a_certificate_host_key_is_refused() {
        let (_dir, known) = store("ssh-certificate-host-key");
        let certificate = russh::keys::Certificate::from_openssh(CERTIFICATE_HOST_KEY)
            .expect("the fixture certificate parses");
        let mut handler = ClientHandler {
            host: "127.0.0.1".to_owned(),
            port: 22,
            expected: None,
            known_hosts: known,
            observed: ObservedKey::default(),
        };
        let error = handler
            .check_server_key(&PublicKeyOrCertificate::Certificate(certificate))
            .await
            .expect_err("a certificate host key is not a pinned key");
        assert!(
            matches!(error, SshError::Connect { .. }),
            "the refusal is a typed SSH error, not {error:?}"
        );
        assert!(
            error.to_string().contains("certificate host key"),
            "the refusal names the reason: {error}"
        );
    }

    /// A ZERO MAX-PACKET ANSWER IS A TYPED ERROR, NOT A STALL.
    ///
    /// The channel-open confirmation carries the peer's maximum packet size, and a peer that
    /// answers zero must not make a write wait on a window that can never be filled. The client
    /// must answer with a typed error, and the runtime must keep running while it does.
    ///
    /// MUTATION: drop the zero check in russh's `reserve_writable_chunk` (0.65 fixed it) -> the
    /// write waits forever and the outer timeout fires.
    #[tokio::test]
    async fn a_zero_max_packet_server_is_a_typed_error_not_a_stall() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (_dir, known) = store("ssh-zero-max-packet");
        let server = TestServer::start_zero_max_packet(host_key(), "pw").await;
        let ticks = Arc::new(AtomicUsize::new(0));
        let ticker = {
            let ticks = Arc::clone(&ticks);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    ticks.fetch_add(1, Ordering::SeqCst);
                }
            })
        };

        let outcome = tokio::time::timeout(Duration::from_secs(10), async {
            match connect(
                "127.0.0.1",
                server.port(),
                "tester",
                &password("pw"),
                24,
                80,
                Some(server.fingerprint()),
                &known,
            )
            .await
            {
                Err(error) => Some(error),
                Ok(session) => session
                    .write(
                        b"malformed server",
                        std::time::Instant::now() + Duration::from_secs(5),
                    )
                    .await
                    .err(),
            }
        })
        .await
        .expect("the client must not hang on a zero max-packet server");
        ticker.abort();

        let error = outcome.expect("a zero max-packet server must not silently accept the write");
        assert!(
            matches!(
                error,
                SshError::Channel { .. } | SshError::Backend { .. } | SshError::WriteTimeout
            ),
            "the refusal is a typed SSH error, not {error:?}"
        );
        assert!(
            ticks.load(Ordering::SeqCst) > 0,
            "the runtime kept running while the client was busy"
        );
    }

    /// THE LOCKFILE THE BINARY IS BUILT FROM PINS THE PATCHED SSH STACK.
    ///
    /// The behavioural tests prove today's dependency behaves, but none of them notices a
    /// lockfile regression (russh back to 0.55, the forked ssh-key crate returning). This guard
    /// reads `device/Cargo.lock` itself and fails if the russh family moves back below the
    /// versions that clear the known advisories (RUSTSEC-2026-0495, RUSTSEC-2026-0153).
    #[test]
    fn the_lockfile_pins_the_patched_russh_family() {
        fn parse(version: &str) -> (u64, u64, u64) {
            let mut parts = version
                .split('.')
                .map(|part| part.parse::<u64>().unwrap_or(0));
            (
                parts.next().unwrap_or(0),
                parts.next().unwrap_or(0),
                parts.next().unwrap_or(0),
            )
        }
        fn version_of<'a>(lock: &'a str, package: &str) -> Option<&'a str> {
            lock.split("[[package]]").skip(1).find_map(|block| {
                let mut name = None;
                let mut version = None;
                for line in block.lines() {
                    let line = line.trim();
                    if let Some(value) = line.strip_prefix("name = \"") {
                        name = value.strip_suffix('"');
                    } else if let Some(value) = line.strip_prefix("version = \"") {
                        version = value.strip_suffix('"');
                    }
                }
                (name == Some(package)).then_some(version).flatten()
            })
        }

        let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.lock"))
            .expect("the device workspace lockfile is readable");
        let russh = version_of(&lock, "russh").expect("russh is a locked dependency");
        assert!(
            parse(russh) >= (0, 65, 0),
            "russh {russh} is below the patched 0.65.0 (RUSTSEC-2026-0495)"
        );
        let cryptovec =
            version_of(&lock, "russh-cryptovec").expect("russh-cryptovec is a locked dependency");
        assert!(
            parse(cryptovec) >= (0, 60, 3),
            "russh-cryptovec {cryptovec} is below the patched 0.60.3 (RUSTSEC-2026-0153)"
        );
        assert!(
            version_of(&lock, "internal-russh-forked-ssh-key").is_none(),
            "the forked ssh-key crate is back in the lockfile"
        );
    }
}
