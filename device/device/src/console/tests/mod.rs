use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use summrise_protocol::revocations::PeerRevocationsV1;
use summrise_protocol::ControlStateV1;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::{accept_hdr_async, WebSocketStream};

use super::*;
use crate::capabilities::terminal;
use crate::node::EPOCH_TEST_LOCK;
use crate::test_support::TempDir;
use summrise_core::grant::{canonical_message, Grant, GrantEnvelope};
use summrise_core::{Holder, HolderKind};
use summrise_protocol::enrollment::{EnrollmentEnvelope, EnrollmentV1};

mod calls;
mod control;
mod node_identity;
mod registration;
mod serving;
mod subscriptions;

const SIGNING_SEED: [u8; 32] = [0x51; 32];
const TOKEN: [u8; 32] = [0x6b; 32];

/// The holder a granted console frame arrives as: a grant through the console.
fn grant_holder() -> Holder {
    Holder {
        kind: HolderKind::Grant,
        token_id: None,
    }
}

/// **A GRANTED FRAME'S WORK IS SESSION-BOUND (round 27).** A grant is a client credential, so a
/// device-scope transaction is no longer its to begin: the frame works inside a session and
/// rides that session's transaction, which it passes on the calls that name no session
/// (`files.*`, `runs.exec`). The session is created directly on the registry, so the test still
/// measures only the frame's own audit pair.
async fn begin_frame_session(server: &DeviceServer) -> String {
    let session = server
        .terminal_registry()
        .create(
            grant_holder(),
            None,
            terminal::CreateTarget::Pty { shell: None },
            24,
            80,
        )
        .await
        .expect("a local shell for the granted frame");
    server
        .txns()
        .begin(
            grant_holder(),
            "console test session work",
            Some(summrise_core::SessionRef::new(session.as_str())),
            None,
            now_ms(),
        )
        .expect("a session-bound transaction begins")
        .id()
        .as_str()
        .to_owned()
}

/// The call a frame sends, riding the session's transaction on a tool that names no session:
/// the umbrella is the transaction's, so the id is the whole contract.
fn with_txn(call: Value, txn: &str) -> Value {
    let mut call = call;
    call["params"]["arguments"]["txn"] = json!(txn);
    call
}

/// The same for a session: the frame inherits it by the session its arguments name.
fn begin_session_txn(server: &DeviceServer, session: &terminal::SessionId) {
    server
        .txns()
        .begin(
            grant_holder(),
            "console test session work",
            Some(summrise_core::SessionRef::new(session.as_str())),
            None,
            now_ms(),
        )
        .expect("a session-bound transaction begins");
}

/// The console's operator door, as the console channel derives it.
fn console_holder() -> Holder {
    Holder {
        kind: HolderKind::Console,
        token_id: Some("operator".to_owned()),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn device_id() -> String {
    "ab".repeat(32)
}

fn token() -> String {
    hex(&TOKEN)
}

fn signing() -> SigningKey {
    SigningKey::from_bytes(&SIGNING_SEED)
}

/// A pin over a unique empty path: the control-state tests never apply a snapshot, so nothing
/// is written and no two tests share a file.
fn no_revocations() -> crate::revocations::RevocationPin {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let unique = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    crate::revocations::RevocationPin::new(&std::env::temp_dir().join(format!(
        "summrise-revocations-{}-{unique}",
        std::process::id()
    )))
}

/// The control-state tests' `handle_control`, over an empty pin.
fn handle_test_control(frame: &RemoteFrame, key: Option<&VerifyingKey>) -> bool {
    handle_control(frame, key, 0, &no_revocations())
}

fn endpoint(url: &str) -> ConsoleEndpoint {
    ConsoleEndpoint {
        channel_url: format!("{url}/devices/{}/channel", device_id()),
        device_id: device_id(),
        token: token(),
        pin: None,
    }
}

fn now_ms() -> i64 {
    crate::http::now_ms()
}

fn grant(tools: &[&str], expires_at_ms: u64) -> GrantEnvelope {
    grant_allowing(tools, expires_at_ms, false)
}

/// A grant whose signed `allow_destructive` is exactly `allow_destructive`.
fn grant_allowing(tools: &[&str], expires_at_ms: u64, allow_destructive: bool) -> GrantEnvelope {
    signed_by(
        &signing(),
        Grant {
            device_id: device_id(),
            tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
            expires_at_ms,
            allow_destructive,
            // One nonce per grant, as the console's signer does it: a frame built twice in a test
            // must carry the same nonce for the replay check to have something to compare.
            nonce: "5a5a".repeat(8),
            grant_epoch: 0,
        },
    )
}

fn signed_by(key: &SigningKey, grant: Grant) -> GrantEnvelope {
    let signature = key.sign(canonical_message(&grant).as_bytes());
    GrantEnvelope {
        grant,
        signature: hex(&signature.to_bytes()),
    }
}

/// A grant at one epoch, so a call can be read against a pin the test controls.
fn grant_at_epoch(tools: &[&str], expires_at_ms: u64, grant_epoch: u64) -> GrantEnvelope {
    signed_by(
        &signing(),
        Grant {
            device_id: device_id(),
            tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
            expires_at_ms,
            allow_destructive: false,
            nonce: "6b6b".repeat(8),
            grant_epoch,
        },
    )
}

/// A handler with its own data directory and files root.
fn fixture(label: &str) -> (DeviceServer, Config, TempDir) {
    let dir = TempDir::new(label);
    let install = dir.join("install");
    let data = dir.join("data");
    let files_root = dir.join("workspace");
    for path in [&install, &data, &files_root] {
        fs::create_dir_all(path).expect("the fixture directory is creatable");
    }
    let config = Config {
        install,
        data,
        port: 0,
        token_file: dir.join("token"),
        files_root,
        files_shared_root: None,
        release_version: None,
        release_sha: None,
        release_channel: None,
        supervised: false,
        console_url: Some("ws://unused".to_owned()),
        console_token_file: Some(dir.join("console")),
        console_allow_plaintext: true,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        entry: crate::entry::EntryConfig::default(),
    };
    let server = DeviceServer::new(&config, terminal::Limits::default());
    (server, config, dir)
}

fn audit_lines(config: &Config) -> Vec<Value> {
    match fs::read_to_string(config.data.join("events.jsonl")) {
        Ok(contents) => contents
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("the audit log is readable: {error}"),
    }
}

/// Poll the audit log until `matched` accepts one line, or fail at `cap`.
///
/// The audit line for a decision is appended before its answer is queued, so it is the
/// event that says the decision was made. `cap` is a deadlock guard, not a latency
/// assertion: a loaded runner may take seconds to schedule the frame, and the panic names
/// how long was actually waited plus the audit tail, so a cap regression is
/// distinguishable from a slow host.
async fn wait_for_audit(
    config: &Config,
    cap: Duration,
    what: &str,
    mut matched: impl FnMut(&Value) -> bool,
) -> Value {
    let started = std::time::Instant::now();
    tokio::time::timeout(cap, async {
        loop {
            if let Some(line) = audit_lines(config).into_iter().find(|line| matched(line)) {
                return line;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        let tail: Vec<Value> = audit_lines(config).into_iter().rev().take(6).collect();
        panic!(
            "{what} was not audited within {cap:?} (waited {:?}); audit tail: {tail:?}",
            started.elapsed()
        )
    })
}

/// One connection the fake console accepted, with the handshake facts the device sent.
struct Connection {
    uri: String,
    authorization: Option<String>,
    socket: WebSocketStream<tokio::net::TcpStream>,
}

/// A console-shaped listener on loopback: it accepts, records, and hands the socket to the test.
struct FakeConsole {
    url: String,
    connections: mpsc::UnboundedReceiver<Connection>,
    _task: JoinHandle<()>,
}

impl FakeConsole {
    #[allow(clippy::result_large_err)] // the handshake callback's error type is tungstenite's
    async fn start() -> FakeConsole {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let url = format!("ws://{}", listener.local_addr().expect("the bound address"));
        let (sender, connections) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let sender = sender.clone();
                tokio::spawn(async move {
                    let seen = Arc::new(Mutex::new(None));
                    let seen_in = Arc::clone(&seen);
                    let Ok(socket) =
                        accept_hdr_async(stream, move |request: &Request, response: Response| {
                            let authorization = request
                                .headers()
                                .get("authorization")
                                .and_then(|value| value.to_str().ok())
                                .map(str::to_owned);
                            *seen_in.lock().expect("the handshake lock") =
                                Some((request.uri().to_string(), authorization));
                            Ok(response)
                        })
                        .await
                    else {
                        return;
                    };
                    let (uri, authorization) = seen
                        .lock()
                        .expect("the handshake lock")
                        .take()
                        .expect("seen");
                    let _ = sender.send(Connection {
                        uri,
                        authorization,
                        socket,
                    });
                });
            }
        });
        FakeConsole {
            url,
            connections,
            _task: task,
        }
    }

    async fn next(&mut self) -> Connection {
        tokio::time::timeout(Duration::from_secs(5), self.connections.recv())
            .await
            .expect("the device connects")
            .expect("the listener is alive")
    }
}

async fn send_frame<S>(socket: &mut S, frame: Value)
where
    S: futures_util::Sink<WsMessage, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    socket
        .send(WsMessage::text(frame.to_string()))
        .await
        .expect("the frame is sent");
}

/// The next frame that answers a request.
///
/// The host report is unsolicited and rides the same socket, so it can land before or after any
/// answer — the console keys it by `host`, not by `id`. A test that reads "the next frame" after
/// sending a request wants the answer and must not depend on which of the two the loop flushed
/// first.
async fn next_frame<S>(socket: &mut S) -> Value
where
    S: futures_util::Stream<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    loop {
        match socket
            .next()
            .await
            .expect("the socket is open")
            .expect("a frame")
        {
            WsMessage::Text(text) => {
                let frame: Value = serde_json::from_str(text.as_str()).expect("the frame is JSON");
                if frame.get("host").is_some() {
                    continue;
                }
                return frame;
            }
            WsMessage::Close(_) => panic!("the device closed the channel"),
            _ => {}
        }
    }
}

fn read_call(id: u64, path: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": { "path": path } },
    })
}

fn state_call(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": "state.get", "arguments": {} },
    })
}

fn write_call(id: u64, path: &str) -> Value {
    write_call_with(id, path, "must not land")
}

fn write_call_with(id: u64, path: &str, content: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": "files.write",
            "arguments": { "path": path, "content": content }
        },
    })
}

/// The env gate is process-wide; the tests that flip it hold this lock for the whole window,
/// and [`NodeEnvGuard`] clears it on drop so a failed assertion cannot leak it into later
/// tests. The lock is released after the guard (field order), so the clear happens inside it.
static NODE_ENV_LOCK: Mutex<()> = Mutex::new(());

struct NodeEnvGuard;

impl Drop for NodeEnvGuard {
    fn drop(&mut self) {
        std::env::remove_var(NODE_ENV);
    }
}

/// One test's hold on the process-wide env gate: the guard clears the variable, then the lock
/// is released.
struct NodeEnv {
    _guard: NodeEnvGuard,
    _lock: std::sync::MutexGuard<'static, ()>,
}

/// Serialize the env gate and set it for one test's window: `Some(value)` sets it, `None`
/// removes it.
fn node_env(value: Option<&str>) -> NodeEnv {
    let lock = NODE_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match value {
        Some(value) => std::env::set_var(NODE_ENV, value),
        None => std::env::remove_var(NODE_ENV),
    }
    NodeEnv {
        _guard: NodeEnvGuard,
        _lock: lock,
    }
}

/// A console link fixture: a token file naming the node's own id (or [`device_id`] when there
/// is no identity), and an identity in `<data>` when `mint` is true. Returns the kept temp
/// directory, the config, and the minted node id. Rewrite the token file to name another id.
fn node_link(label: &str, mint: bool) -> (TempDir, Config, Option<String>) {
    let dir = TempDir::new(label);
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let node_id = mint.then(|| {
        crate::identity::load_or_mint(&data)
            .expect("the fixture identity is minted")
            .public_hex()
    });
    write_token_file(&dir, node_id.as_deref().unwrap_or(&device_id()));
    let config = Config {
        install: dir.join("install"),
        data,
        port: 0,
        token_file: dir.join("token"),
        files_root: dir.join("workspace"),
        files_shared_root: None,
        release_version: None,
        release_sha: None,
        release_channel: None,
        supervised: false,
        console_url: Some("https://console.example.test".to_owned()),
        console_token_file: Some(dir.join("console-token.json")),
        console_allow_plaintext: true,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        entry: crate::entry::EntryConfig::default(),
    };
    (dir, config, node_id)
}

/// Write the registration file the console hands out: the channel id and a token.
fn write_token_file(dir: &TempDir, channel_id: &str) {
    let token_file = dir.join("console-token.json");
    fs::write(
        &token_file,
        serde_json::json!({"id": channel_id, "token": token()}).to_string(),
    )
    .expect("the registration file is written");
    #[cfg(windows)]
    summrise_winsec::protect_file(&token_file)
        .expect("the fixture token file is protected the way enrollment writes it");
}

/// A channel whose console end is an in-memory pipe of `capacity` bytes.
///
/// The pipe is the reader a test controls: once the test stops reading, the device's next write
/// that does not fit blocks exactly as a console that stopped reading its socket does. A
/// loopback socket is not usable for this — measured on 2026-11-06, the kernel accepted 57
/// 32 KiB frames for an unread peer before the writer waited — so a queue bound would be
/// invisible behind the kernel's own buffer.
async fn piped_console(
    server: &DeviceServer,
    capacity: usize,
) -> (WebSocketStream<tokio::io::DuplexStream>, JoinHandle<bool>) {
    let in_flight = Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT_FRAMES));
    piped_console_with(server, capacity, in_flight).await
}

/// [`piped_console`] with the in-flight semaphore supplied, so a test can hold every permit.
async fn piped_console_with(
    server: &DeviceServer,
    capacity: usize,
    in_flight: Arc<tokio::sync::Semaphore>,
) -> (WebSocketStream<tokio::io::DuplexStream>, JoinHandle<bool>) {
    let (device_side, test_side) = tokio::io::duplex(capacity);
    let endpoint = endpoint("ws://pipe");
    let key = signing().verifying_key();
    let server = server.clone();
    let handle = tokio::spawn(async move {
        let socket = WebSocketStream::from_raw_socket(device_side, Role::Server, None).await;
        let mut last_channel_activity = None;
        serve_with_in_flight(
            socket,
            &endpoint,
            &server,
            Some(&key),
            in_flight,
            &mut last_channel_activity,
        )
        .await
    });
    let console = WebSocketStream::from_raw_socket(test_side, Role::Client, None).await;
    (console, handle)
}

/// The next text frame as JSON, host reports included (unlike [`next_frame`], which skips
/// them). The host tick is unsolicited, so a loop-level test must be able to read it directly.
async fn next_wire_frame<S>(socket: &mut S) -> Value
where
    S: futures_util::Stream<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    loop {
        match socket
            .next()
            .await
            .expect("the channel is open")
            .expect("a frame")
        {
            WsMessage::Text(text) => {
                return serde_json::from_str(text.as_str()).expect("the frame is JSON");
            }
            WsMessage::Close(_) => panic!("the device closed the channel"),
            _ => {}
        }
    }
}

/// A grant the test signs for one frame, with a nonce of its own.
///
/// The shared [`grant`] helper reuses one nonce, which the device's replay log reads as the
/// same consent; a test that sends more than one granted frame needs a nonce per frame.
fn grant_once(tools: &[&str], nonce: &str) -> GrantEnvelope {
    signed_by(
        &signing(),
        Grant {
            device_id: device_id(),
            tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
            expires_at_ms: now_ms() as u64 + 60_000,
            allow_destructive: false,
            nonce: nonce.to_owned(),
            grant_epoch: 0,
        },
    )
}

/// A subscribe frame: a `terminal.read` from `from`, carried as a subscription.
fn subscribe_frame(frame_id: u64, request_id: u64, session: &str, from: u64) -> Value {
    json!({
        "id": frame_id,
        "mcp": json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "tools/call",
            "params": { "name": "terminal.read", "arguments": { "id": session, "cursor": from } },
        }),
        "subscribe": { "session_id": session, "from": from },
        "grant": grant_once(&["terminal.read"], &format!("0{frame_id:02x}")),
    })
}

/// Write a token file whose `enrollment` member is a signed v1 credential.
fn write_credential_file(dir: &TempDir, channel_id: &str, envelope: EnrollmentEnvelope) {
    let token_file = dir.join("console-token.json");
    fs::write(
        &token_file,
        json!({
            "id": channel_id,
            "token": token(),
            "enrollment": envelope,
        })
        .to_string(),
    )
    .expect("the credential file is written");
    #[cfg(windows)]
    summrise_winsec::protect_file(&token_file)
        .expect("the fixture token file is protected the way enrollment writes it");
}

/// Build a credential naming `node`/`peer_key`, signed by the console key `key`.
fn signed_credential(
    key: &SigningKey,
    workspace: &str,
    node: &str,
    peer_key: &str,
) -> EnrollmentEnvelope {
    let body =
        EnrollmentV1::new(workspace, node, peer_key, 2, 1_700_000_000_000).expect("a v1 body");
    let signature =
        summrise_mesh::keys::hex_encode(&key.sign(body.canonical_message().as_bytes()).to_bytes());
    EnrollmentEnvelope {
        enrollment: body,
        signature,
    }
}

fn control_frame(epoch: u64, signer: &SigningKey) -> RemoteFrame {
    control_frame_for(&"ab".repeat(16), epoch, signer)
}

fn control_frame_for(workspace: &str, epoch: u64, signer: &SigningKey) -> RemoteFrame {
    let mut body = ControlStateV1::new(workspace, epoch, 1_000, &"00".repeat(64))
        .expect("a valid control state");
    let signature = signer.sign(body.canonical_message().as_bytes());
    body.signature = hex(&signature.to_bytes());
    RemoteFrame {
        id: 0,
        mcp: None,
        subscribe: None,
        events: None,
        unsubscribe: None,
        grant: None,
        token: None,
        principal: None,
        trace: None,
        control: Some(body),
        entry: None,
        revocations: None,
        entry_stream: None,
        entry_stream_up: None,
        subkey: None,
    }
}

const EPOCH_NOW: u64 = 1_700_000_000_000;

fn principal_call_frame(credential: summrise_protocol::PrincipalCredential) -> RemoteFrame {
    RemoteFrame {
        id: 7,
        mcp: Some(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "state.get", "arguments": {} },
        })),
        subscribe: None,
        events: None,
        unsubscribe: None,
        grant: None,
        token: None,
        principal: Some(credential),
        trace: None,
        control: None,
        entry: None,
        revocations: None,
        entry_stream: None,
        entry_stream_up: None,
        subkey: None,
    }
}

/// A signed revocation frame, built exactly as the console writes it.
fn revocation_frame(
    workspace: &str,
    epoch: u64,
    peers: &[&str],
    signer: &SigningKey,
) -> RemoteFrame {
    let peers: Vec<String> = peers.iter().map(|peer| (*peer).to_owned()).collect();
    let mut body = PeerRevocationsV1::new(workspace, epoch, 1_000, peers, &"00".repeat(64))
        .expect("a valid revocation body");
    body.signature = hex(&signer.sign(body.canonical_message().as_bytes()).to_bytes());
    RemoteFrame {
        id: 0,
        mcp: None,
        subscribe: None,
        events: None,
        unsubscribe: None,
        grant: None,
        token: None,
        principal: None,
        trace: None,
        control: None,
        entry: None,
        revocations: Some(body),
        entry_stream: None,
        entry_stream_up: None,
        subkey: None,
    }
}
