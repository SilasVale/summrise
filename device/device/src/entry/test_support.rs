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
use crate::config::role_file::{ControlDeployment, HubEntryConfig};
use crate::config::{Config, Role, RoleConfig};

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
            control: ControlDeployment::default(),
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
        mcp: None,
        auth: None,
        audit: Arc::new(crate::mcp::Audit::new(&dir)),
        audit_index: None,
        reads: None,
        control: None,
        feeds: Arc::new(door::StreamRegistry::default()),
        viewer_caps: Arc::new(super::stream::ViewerCaps::new(
            super::stream::MAX_VIEWERS_TOTAL,
        )),
        terminal_streams: None,
        events: None,
    }
}

/// A door state with a real [`EntryAuth`] over a [`FakeControlPlane`]: the public router a
/// browser request travels, the fake counting upstream calls, and the temp root the audit rows
/// land in (`dir/events.jsonl`).
pub(crate) struct AuthDoor {
    pub(crate) state: DoorState,
    pub(crate) control: Arc<FakeControlPlane>,
    pub(crate) auth: Arc<EntryAuth>,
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
        mcp: None,
        auth: Some(Arc::clone(&auth)),
        audit: Arc::new(crate::mcp::Audit::new(&dir)),
        audit_index: None,
        reads: None,
        control: None,
        feeds: Arc::new(door::StreamRegistry::default()),
        viewer_caps: Arc::new(super::stream::ViewerCaps::new(
            super::stream::MAX_VIEWERS_TOTAL,
        )),
        terminal_streams: None,
        events: None,
    };
    AuthDoor {
        state,
        control,
        auth,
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

    /// A live assertion cookie, minted now.
    pub(crate) fn live_cookie(&self) -> String {
        let now = self.now_ms();
        self.cookie_for(now, now + 300_000)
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

/// The root and epoch-1 subkey seeds of the mounted-control fixture (the hub's one control role
/// and the entry's assertion trust are built from the same pair).
const CONTROL_ROOT_SEED: [u8; 32] = [0x41; 32];
const CONTROL_SUBKEY_SEED: [u8; 32] = [0x42; 32];

/// A hub entry started over a real opened control role: the fixture the control-mount tests
/// drive through the public door (cookie assertion, CSRF/origin, ingress rows, pre-auth).
pub(crate) struct ControlDoor {
    pub(crate) address: SocketAddr,
    pub(crate) workspace: String,
    pub(crate) epoch: u64,
    /// The hub's own node id (its registry row + `/fleet` row).
    pub(crate) hub_node_id: String,
    /// The entry process's holder public key (64 hex): the assertion's `holder` must name it.
    pub(crate) holder: String,
    pub(crate) root: ed25519_dalek::SigningKey,
    pub(crate) subkey: ed25519_dalek::SigningKey,
    /// The temp data directory (`events.jsonl` is written here).
    pub(crate) data: PathBuf,
    /// The hub audit index the opened control role writes its action rows to.
    pub(crate) audit_index: Arc<super::audit_log::AuditLog>,
    _door: EntryDoor,
    _dir: crate::test_support::TempDir,
}

/// A real hub runtime opened over a fresh data directory and the fixture control root/subkey,
/// before any door binds: the production control role, the hub audit index and the entry auth
/// facts, ready for `entry::serve_entry_with_mcp` or a direct `ReadState::production` call.
pub(crate) struct HubFixture {
    /// Keeps the temp tree alive for the fixture's duration.
    pub(crate) _dir: crate::test_support::TempDir,
    /// The resolved hub configuration the runtime was opened from.
    pub(crate) config: Config,
    /// The opened hub runtime (`auth`, `control`, `control_state`, `audit_index`, identity).
    pub(crate) runtime: crate::hub::HubRuntime,
    /// The control root key the fixture is pinned to, for minting assertion cookies.
    pub(crate) root: ed25519_dalek::SigningKey,
}

/// Open a real hub runtime with the fixture control root/subkey and the same seed files
/// `control_door_with` writes. `configure` may set the mesh broker/relay before the open.
pub(crate) fn open_hub_fixture(label: &str, configure: impl FnOnce(&mut Config)) -> HubFixture {
    use std::fs;

    let dir = crate::test_support::TempDir::new(label);
    let data = dir.join("data");
    let control_dir = data.join("control");
    fs::create_dir_all(&control_dir).expect("the control dir");
    fs::create_dir_all(data.join("install")).expect("the install dir");
    fs::create_dir_all(data.join("workspace")).expect("the files root");
    let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
    let root = ed25519_dalek::SigningKey::from_bytes(&CONTROL_ROOT_SEED);
    let subkey = ed25519_dalek::SigningKey::from_bytes(&CONTROL_SUBKEY_SEED);
    fn write_private(path: &Path, text: &str) {
        fs::write(path, text).expect("the fixture file is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
        }
    }
    write_private(
        &control_dir.join("subkey.seed"),
        &format!("{}\n", auth::hex(&CONTROL_SUBKEY_SEED)),
    );
    let certificate = summrise_protocol::sign_subkey(
        &root,
        1,
        &subkey.verifying_key(),
        now.saturating_sub(1_000),
    );
    write_private(
        &control_dir.join("subkey.cert.json"),
        &serde_json::to_string(&certificate.to_value()).expect("cert json"),
    );
    let mut config = config(&data);
    config.role.control.min_epoch = 1;
    configure(&mut config);
    let runtime = crate::hub::open_with_root(&config, root.verifying_key(), now)
        .expect("the hub control role opens");
    HubFixture {
        _dir: dir,
        config,
        runtime,
        root,
    }
}

/// One root- or subkey-signed assertion cookie for `holder`, workspace, role and epoch.
pub(crate) fn assertion_cookie(
    signing: &ed25519_dalek::SigningKey,
    workspace: &str,
    role: summrise_protocol::principal::Role,
    epoch: u64,
    holder: &str,
    issued_at_ms: u64,
    expires_at_ms: u64,
) -> String {
    use ed25519_dalek::Signer as _;
    use summrise_protocol::principal::{Audience, Policy, PrincipalAssertion, ASSERTION_VERSION};
    let claims = PrincipalAssertion {
        v: ASSERTION_VERSION,
        workspace: workspace.to_owned(),
        principal: "11".repeat(16),
        role,
        services: None,
        grant_epoch: epoch,
        issued_at_ms,
        expires_at_ms,
        audience: Audience::Workspace,
        policy: Policy::Open,
        holder: holder.to_owned(),
        allow_destructive: false,
        nonce: auth::random_hex(16),
    };
    let signature = signing.sign(claims.canonical_message().as_bytes());
    let envelope = summrise_protocol::AssertionEnvelope {
        assertion: claims,
        signature: auth::hex(&signature.to_bytes()),
    };
    auth::encode_assertion(&envelope)
}

/// Start the real hub entry over an opened hub control role: the fixture opens the control store
/// (workspace + epoch-1 subkey certificate + hub self-enrollment) and mounts the control and
/// pre-auth routers exactly as production `serve_entry` does.
pub(crate) async fn control_door() -> ControlDoor {
    control_door_with(|_| {}).await
}

/// [`control_door`] with one hook over the door state before it is served (the read-handler
/// tests attach their read state here).
pub(crate) async fn control_door_with(
    configure: impl FnOnce(&mut super::door::DoorState),
) -> ControlDoor {
    use std::fs;

    let dir = crate::test_support::TempDir::new("control-door");
    let data = dir.join("data");
    let control_dir = data.join("control");
    fs::create_dir_all(&control_dir).expect("the control dir");
    let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
    let root = ed25519_dalek::SigningKey::from_bytes(&CONTROL_ROOT_SEED);
    let subkey = ed25519_dalek::SigningKey::from_bytes(&CONTROL_SUBKEY_SEED);
    fn write_private(path: &Path, text: &str) {
        fs::write(path, text).expect("the fixture file is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
        }
    }
    write_private(
        &control_dir.join("subkey.seed"),
        &format!("{}\n", auth::hex(&CONTROL_SUBKEY_SEED)),
    );
    let certificate = summrise_protocol::sign_subkey(
        &root,
        1,
        &subkey.verifying_key(),
        now.saturating_sub(1_000),
    );
    write_private(
        &control_dir.join("subkey.cert.json"),
        &serde_json::to_string(&certificate.to_value()).expect("cert json"),
    );
    let mut config = config(&data);
    config.role.control.min_epoch = 1;
    let runtime = crate::hub::open_with_root(&config, root.verifying_key(), now)
        .expect("the hub control role opens");
    let workspace = runtime.control.workspace_id().as_hex();
    let epoch = runtime.control.grant_epoch();
    let hub_node_id = runtime.identity.public_hex();
    let target = format!("page:{}", &hub_node_id[..32]);
    let control_state = runtime.control_state.clone();
    let audit_index = Arc::clone(&runtime.audit_index);
    let crate::entry::HubAuthFacts {
        control,
        root_key,
        subkey: subkey_key,
        subkey_certificate,
        subkey_min_epoch,
        workspace_pin,
    } = runtime.auth;
    let identity = crate::identity::load_or_mint(&data).expect("the device identity");
    let sessions = super::sessions::EntrySessions::open(&data).expect("the entry sessions");
    let auth = Arc::new(super::auth::EntryAuth::new(
        sessions,
        control,
        root_key,
        subkey_key,
        subkey_certificate,
        subkey_min_epoch,
        workspace_pin,
        target.clone(),
        Arc::new(vec!["localhost".to_owned()]),
        Arc::new(|| u64::try_from(crate::http::now_ms()).unwrap_or(0)),
    ));
    // The entry process's holder key: an assertion must name it for the proof to verify.
    let holder = auth.holder_hex();
    let mut state = super::door::DoorState {
        page: Arc::new(summrise_console_page::StaticPage::new("test")),
        identity: Arc::new(identity),
        role: Role::Hub,
        allowed_hosts: Arc::new(vec!["localhost".to_owned()]),
        trusted_proxy: None,
        version: Arc::from("test"),
        started: std::time::Instant::now(),
        browser: None,
        mcp: None,
        auth: Some(auth),
        audit: Arc::new(crate::mcp::Audit::new(&data)),
        audit_index: Some(Arc::clone(&audit_index)),
        reads: None,
        control: Some(control_state),
        feeds: Arc::new(door::StreamRegistry::default()),
        viewer_caps: Arc::new(super::stream::ViewerCaps::new(
            super::stream::MAX_VIEWERS_TOTAL,
        )),
        terminal_streams: None,
        events: None,
    };
    configure(&mut state);
    let door = door::serve(
        "127.0.0.1:0".parse().expect("an address"),
        door::public_router(state),
    )
    .await
    .expect("the hub entry binds");
    ControlDoor {
        address: door.address,
        workspace,
        epoch,
        hub_node_id,
        holder,
        root,
        subkey,
        data,
        audit_index,
        _door: door,
        _dir: dir,
    }
}

impl ControlDoor {
    /// A live root-signed assertion cookie for `role` at the current epoch.
    pub(crate) fn cookie(&self, role: summrise_protocol::principal::Role) -> String {
        let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        self.cookie_with(&self.root, role, self.epoch, now, now + 300_000)
    }

    /// A live root-signed assertion for another workspace: the entry pin refuses it.
    pub(crate) fn foreign_cookie(&self, role: summrise_protocol::principal::Role) -> String {
        let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        self.cookie_for_workspace(
            &self.root,
            &"99".repeat(16),
            role,
            self.epoch,
            now,
            now + 300_000,
        )
    }

    /// A live subkey-signed assertion cookie for `role`, carrying `epoch`.
    pub(crate) fn subkey_cookie(
        &self,
        role: summrise_protocol::principal::Role,
        epoch: u64,
    ) -> String {
        let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        self.cookie_with(&self.subkey, role, epoch, now, now + 300_000)
    }

    /// A root-signed assertion cookie for `role` at `epoch` (window `[issued, expires]`).
    pub(crate) fn cookie_with(
        &self,
        signing: &ed25519_dalek::SigningKey,
        role: summrise_protocol::principal::Role,
        epoch: u64,
        issued_at_ms: u64,
        expires_at_ms: u64,
    ) -> String {
        self.cookie_for_workspace(
            signing,
            &self.workspace,
            role,
            epoch,
            issued_at_ms,
            expires_at_ms,
        )
    }

    fn cookie_for_workspace(
        &self,
        signing: &ed25519_dalek::SigningKey,
        workspace: &str,
        role: summrise_protocol::principal::Role,
        epoch: u64,
        issued_at_ms: u64,
        expires_at_ms: u64,
    ) -> String {
        assertion_cookie(
            signing,
            workspace,
            role,
            epoch,
            &self.holder,
            issued_at_ms,
            expires_at_ms,
        )
    }

    /// One raw HTTP request to the door: loopback Host, optional assertion cookie and Origin.
    pub(crate) fn request(
        &self,
        method: &str,
        path: &str,
        cookie: Option<&str>,
        origin: Option<&str>,
        body: &str,
    ) -> String {
        let mut head = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n");
        if let Some(cookie) = cookie {
            head.push_str(&format!("Cookie: summrise_entry={cookie}\r\n"));
        }
        if let Some(origin) = origin {
            head.push_str(&format!("Origin: {origin}\r\n"));
        }
        if !body.is_empty() {
            head.push_str("Content-Type: application/json\r\n");
        }
        head.push_str(&format!(
            "Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ));
        head
    }

    /// One control request through the real door with `method`/`path`, a cookie, the same-origin
    /// header on state-changing methods, and an optional JSON body.
    pub(crate) async fn call(
        &self,
        method: &str,
        path: &str,
        cookie: Option<&str>,
        body: &str,
    ) -> String {
        let origin =
            matches!(method, "POST" | "PUT" | "DELETE" | "PATCH").then_some("https://localhost");
        let raw = self.request(method, path, cookie, origin, body);
        http(self.address, &raw).await
    }

    /// The hub audit index's rows, newest first (as `/audit` reads them).
    pub(crate) fn index_rows(&self) -> Vec<serde_json::Value> {
        self.audit_index.newest(100_000)
    }

    /// The parsed `events.jsonl` rows written so far.
    pub(crate) fn audit_rows(&self) -> Vec<serde_json::Value> {
        std::fs::read_to_string(self.data.join("events.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect()
    }
}
