//! Shared fixtures for the hub entry's tests: a loopback HTTP door started on an ephemeral port,
//! and a plain-TCP client that speaks HTTP/1.1 to it.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use summrise_console_page::StaticPage;
use summrise_mesh::Identity;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use super::auth::{self, EntryAuth};
use super::door::{self, DoorState, EntryDoor};
use super::sessions::EntrySessions;
use super::upstream::fake::FakeControlPlane;
use super::upstream::ControlPlane;
use super::HubAuthFacts;
use crate::config::{Config, HubEntryConfig, Role, RoleConfig};

/// A unique temporary directory for one test.
pub(crate) fn temp_dir(name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "summrise-entry-{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("a temporary directory");
    dir
}

/// The root-signing seed every auth-door fixture mints under (mirrors `auth.rs`'s test root).
const AUTH_DOOR_ROOT_SEED: [u8; 32] = [0x11; 32];
/// The auth-door fixture's proof target (`page:<32 hex>`).
const AUTH_DOOR_TARGET: &str = "page:00112233445566778899aabbccddeeff";

/// The fixture auth facts: a fake control plane, a test root key and the workspace pin.
pub(crate) fn test_facts(control: Arc<FakeControlPlane>) -> HubAuthFacts {
    use ed25519_dalek::SigningKey;
    let root = SigningKey::from_bytes(&AUTH_DOOR_ROOT_SEED);
    HubAuthFacts {
        control: control as Arc<dyn ControlPlane>,
        root_key: Some(root.verifying_key()),
        subkey: None,
        subkey_certificate: None,
        subkey_min_epoch: 0,
        workspace_pin: Some(("07".repeat(16), 1)),
    }
}

/// A complete hub configuration for the door tests: hub role, ephemeral loopback entry port and
/// `localhost` as the allowed Host.
pub(crate) fn config(data: &Path) -> Config {
    Config {
        install: data.join("install"),
        data: data.to_path_buf(),
        port: 0,
        token_file: data.join("token"),
        files_root: data.join("workspace"),
        files_shared_root: None,
        release_version: None,
        release_sha: None,
        release_channel: None,
        supervised: false,
        console_url: None,
        console_token_file: None,
        console_allow_plaintext: false,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        role: RoleConfig {
            role: Role::Hub,
            hub_entry: HubEntryConfig {
                bind: "127.0.0.1:0".parse().expect("an address"),
                allowed_hosts: vec!["localhost".to_owned()],
                trusted_proxy: None,
            },
            control: crate::config::ControlDeployment::default(),
        },
    }
}

/// A door running on an ephemeral loopback port.
pub(crate) struct StartedDoor {
    pub(crate) address: SocketAddr,
    pub(crate) identity: Identity,
    /// Kept alive for the test's duration; dropping it stops the listener.
    _door: EntryDoor,
}

/// A served door that also has a real [`EntryAuth`]: the fixture's cookies verify, so a test
/// can drive the gate of a WS route over a real loopback connection (GU-N7-5).
pub(crate) struct ServedAuthDoor {
    pub(crate) address: SocketAddr,
    pub(crate) auth_door: AuthDoor,
    /// Kept alive for the test's duration; dropping it stops the listener.
    _door: EntryDoor,
}

/// Start the real hub entry over [`auth_door`]'s state (auth present, host `localhost`).
pub(crate) async fn served_auth_door() -> ServedAuthDoor {
    let auth_door = auth_door();
    let door = door::serve(
        "127.0.0.1:0".parse().expect("an address"),
        door::public_router(auth_door.state.clone()),
    )
    .await
    .expect("the door binds");
    ServedAuthDoor {
        address: door.address,
        auth_door,
        _door: door,
    }
}

/// Start the real hub entry over the no-auth fixture state (auth present is `auth_door`'s, and
/// `serve_entry`'s is covered by `entry::mod`'s role/startup tests).
pub(crate) async fn start() -> StartedDoor {
    let state = state();
    let identity = (*state.identity).clone();
    let door = door::serve(
        "127.0.0.1:0".parse().expect("an address"),
        door::public_router(state),
    )
    .await
    .expect("the door binds");
    StartedDoor {
        address: door.address,
        identity,
        _door: door,
    }
}

/// A router state for tests that exercise the public router without a listener.
pub(crate) fn state() -> DoorState {
    let dir = temp_dir("state");
    let identity = crate::identity::load_or_mint(&dir).expect("a device identity");
    DoorState {
        page: Arc::new(StaticPage::new("")),
        identity: Arc::new(identity),
        role: Role::Hub,
        allowed_hosts: Arc::new(vec!["localhost".to_owned()]),
        trusted_proxy: None,
        version: Arc::from("test"),
        started: std::time::Instant::now(),
        browser: None,
        auth: None,
        audit: Arc::new(crate::mcp::Audit::new(&dir)),
        control: None,
        feeds: Arc::new(door::StreamRegistry::default()),
        viewer_caps: Arc::new(super::stream::ViewerCaps::new(
            super::stream::MAX_VIEWERS_TOTAL,
        )),
        terminal_streams: None,
    }
}

/// A door state with a real [`EntryAuth`] over a [`FakeControlPlane`]: the public router a
/// browser request travels, the fake counting upstream calls, and the temp root the audit rows
/// land in (`dir/events.jsonl`).
pub(crate) struct AuthDoor {
    pub(crate) state: DoorState,
    pub(crate) control: Arc<FakeControlPlane>,
    pub(crate) auth: Arc<EntryAuth>,
    /// The fixture root: sessions under `sessions/`, the audit log at `events.jsonl`.
    pub(crate) dir: PathBuf,
    now: Arc<AtomicU64>,
}

/// A door with auth and a scripted fake control plane.
pub(crate) fn auth_door() -> AuthDoor {
    auth_door_with(FakeControlPlane::new())
}

/// [`auth_door`] with a pre-scripted (or delayed) fake.
pub(crate) fn auth_door_with(control: FakeControlPlane) -> AuthDoor {
    use ed25519_dalek::SigningKey;
    let dir = temp_dir("auth-door");
    let sessions_dir = dir.join("sessions");
    std::fs::create_dir_all(&sessions_dir).expect("the sessions directory");
    let identity_dir = dir.join("identity");
    std::fs::create_dir_all(&identity_dir).expect("the identity directory");
    let identity = crate::identity::load_or_mint(&identity_dir).expect("a device identity");
    let sessions = EntrySessions::open(&sessions_dir).expect("an empty session store");
    let control = Arc::new(control);
    let now = Arc::new(AtomicU64::new(
        u64::try_from(crate::http::now_ms()).unwrap_or(0),
    ));
    let clock = Arc::clone(&now);
    let root = SigningKey::from_bytes(&AUTH_DOOR_ROOT_SEED);
    let auth = Arc::new(EntryAuth::new(
        sessions,
        Arc::clone(&control) as Arc<dyn ControlPlane>,
        Some(root.verifying_key()),
        None,
        None,
        0,
        Some(("07".repeat(16), 1)),
        AUTH_DOOR_TARGET.to_owned(),
        Arc::new(vec!["localhost".to_owned()]),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    ));
    let state = DoorState {
        page: Arc::new(StaticPage::new("")),
        identity: Arc::new(identity),
        role: Role::Hub,
        allowed_hosts: Arc::new(vec!["localhost".to_owned()]),
        trusted_proxy: None,
        version: Arc::from("test"),
        started: std::time::Instant::now(),
        browser: None,
        auth: Some(Arc::clone(&auth)),
        audit: Arc::new(crate::mcp::Audit::new(&dir)),
        control: None,
        feeds: Arc::new(door::StreamRegistry::default()),
        viewer_caps: Arc::new(super::stream::ViewerCaps::new(
            super::stream::MAX_VIEWERS_TOTAL,
        )),
        terminal_streams: None,
    };
    AuthDoor {
        state,
        control,
        auth,
        dir,
        now,
    }
}

impl AuthDoor {
    /// The public router over this door's state (hygiene/host layers included, as served).
    pub(crate) fn router(&self) -> axum::Router {
        door::public_router(self.state.clone())
    }

    /// The fixture clock's current reading, in Unix milliseconds.
    pub(crate) fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }

    /// One root-signed assertion cookie (`summrise_entry=...`) valid over `[issued, expires]`.
    pub(crate) fn cookie_for(&self, issued_at_ms: u64, expires_at_ms: u64) -> String {
        self.mint(
            "07".repeat(16),
            issued_at_ms,
            expires_at_ms,
            summrise_protocol::Role::Operator,
            false,
        )
    }

    /// A live assertion cookie minted for another workspace: the door's workspace pin refuses it.
    pub(crate) fn foreign_cookie(&self) -> String {
        let now = self.now_ms();
        self.mint(
            "08".repeat(16),
            now,
            now + 300_000,
            summrise_protocol::Role::Operator,
            false,
        )
    }

    /// A live assertion cookie, minted now.
    pub(crate) fn live_cookie(&self) -> String {
        let now = self.now_ms();
        self.cookie_for(now, now + 300_000)
    }

    /// An expired assertion cookie.
    pub(crate) fn expired_cookie(&self) -> String {
        let now = self.now_ms();
        self.cookie_for(now.saturating_sub(1_200_000), now.saturating_sub(600_000))
    }

    /// A tampered assertion cookie: the role raised to admin after signing, so the root
    /// signature no longer covers the claims.
    pub(crate) fn tampered_cookie(&self) -> String {
        let now = self.now_ms();
        self.mint(
            "07".repeat(16),
            now,
            now + 300_000,
            summrise_protocol::Role::Admin,
            true,
        )
    }

    fn mint(
        &self,
        workspace: String,
        issued_at_ms: u64,
        expires_at_ms: u64,
        role: summrise_protocol::Role,
        tamper_after_signing: bool,
    ) -> String {
        use ed25519_dalek::{Signer as _, SigningKey};
        use summrise_protocol::{
            AssertionEnvelope, Audience, Policy, PrincipalAssertion, ASSERTION_VERSION,
        };
        let root = SigningKey::from_bytes(&AUTH_DOOR_ROOT_SEED);
        let signed_role = if tamper_after_signing {
            summrise_protocol::Role::Operator
        } else {
            role
        };
        let claims = PrincipalAssertion {
            v: ASSERTION_VERSION,
            workspace,
            principal: "00".repeat(16),
            role: signed_role,
            services: None,
            grant_epoch: 1,
            issued_at_ms,
            expires_at_ms,
            audience: Audience::Workspace,
            policy: Policy::Open,
            holder: self.auth.holder_hex(),
            allow_destructive: false,
            nonce: auth::random_hex(16),
        };
        let signature = root.sign(claims.canonical_message().as_bytes());
        let mut claims = claims;
        if tamper_after_signing {
            claims.role = role;
        }
        let envelope = AssertionEnvelope {
            assertion: claims,
            signature: auth::hex(&signature.to_bytes()),
        };
        format!(
            "{}={}",
            auth::ASSERTION_COOKIE,
            auth::encode_assertion(&envelope)
        )
    }

    /// Every audit line in the fixture log, parsed. An absent log is zero lines.
    pub(crate) fn events(&self) -> Vec<serde_json::Value> {
        let contents = std::fs::read_to_string(self.dir.join("events.jsonl")).unwrap_or_default();
        contents
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect()
    }
}

/// One plain TCP connection to the fixture entry.
pub(crate) async fn tcp_connect(address: SocketAddr) -> TcpStream {
    TcpStream::connect(address)
        .await
        .expect("the entry accepts")
}

/// One raw HTTP exchange: send `request`, read until the server closes, as bytes.
///
/// Every request the tests send carries `connection: close`, so the read ends with the response.
pub(crate) async fn http_raw(address: SocketAddr, request: &str) -> Vec<u8> {
    let mut tcp = tcp_connect(address).await;
    tcp.write_all(request.as_bytes())
        .await
        .expect("the request is written");
    let mut answer = Vec::new();
    tcp.read_to_end(&mut answer)
        .await
        .expect("the answer is read");
    answer
}

/// One raw HTTP exchange whose answer is read until the server closes or goes quiet.
///
/// An upgrade attempt keeps the connection alive even when it is refused (the request asked to
/// upgrade), so the answer's end is the server's silence, not a close.
pub(crate) async fn http_answer(address: SocketAddr, request: &str) -> String {
    let mut tcp = tcp_connect(address).await;
    tcp.write_all(request.as_bytes())
        .await
        .expect("the request is written");
    let mut answer = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        match tokio::time::timeout(std::time::Duration::from_millis(500), tcp.read(&mut buffer))
            .await
        {
            Ok(Ok(0)) | Err(_) => break,
            Ok(Ok(read)) => answer.extend_from_slice(&buffer[..read]),
            Ok(Err(_)) => break,
        }
    }
    String::from_utf8_lossy(&answer).into_owned()
}

/// One raw HTTP exchange, as text. The binary asset routes need [`http_raw`].
pub(crate) async fn http(address: SocketAddr, request: &str) -> String {
    String::from_utf8(http_raw(address, request).await).expect("HTTP is ASCII")
}

/// A GET request with an explicit `Host`, closing the connection after one answer.
pub(crate) fn get(host: &str, path: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
}

/// One request of any method with an optional body, closing the connection after one answer.
pub(crate) fn request(host: &str, method: &str, path: &str, body: &str) -> String {
    format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// One header's value in a raw HTTP answer (the name matched case-insensitively).
pub(crate) fn header<'a>(answer: &'a str, name: &str) -> Option<&'a str> {
    answer.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// The status line of a raw HTTP answer.
pub(crate) fn status(answer: &str) -> &str {
    answer.lines().next().unwrap_or("")
}

/// The body of a raw HTTP answer.
pub(crate) fn body(answer: &str) -> &str {
    answer
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or("")
}
