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
    Auth as ServerAuth, ChannelOpenHandle, Msg, Server, Session as ServerSession, VerifiedPublicKey,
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
