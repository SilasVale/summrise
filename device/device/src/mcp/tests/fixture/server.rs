use super::*;

pub(crate) const TOKEN: [u8; 32] = [0x6b; 32];
pub(crate) fn token_hex() -> String {
    TOKEN.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Write the fixture's device-local approval policy with no `ask_tools`, so tests about unrelated
/// capabilities can call `files.write`/`runs.exec`/`terminal.write` without a local page deciding
/// each one. Approval tests use [`approval_server`] (no policy file: the real defaults) or write
/// their own policy explicitly.
pub(crate) fn relax_approval_policy(data: &std::path::Path) {
    let _ = fs::write(
        data.join("approval-policy.json"),
        serde_json::json!({
            "v": 1,
            "revision": 1,
            "updated_at_ms": 1,
            "default": { "ask_tools": [], "browser_actions": "allow" },
            "clients": {}
        })
        .to_string(),
    );
}

pub(crate) struct Device {
    pub(crate) mcp_url: String,
    pub(crate) config: Config,
    pub(crate) browser: Arc<browser::BrowserRegistry>,
    pub(crate) _dir: TempDir,
    pub(crate) _server: tokio::task::JoinHandle<()>,
}
pub(crate) async fn start(label: &str) -> Device {
    start_with_limits(label, terminal::Limits::default()).await
}

pub(crate) async fn start_with_shared(label: &str) -> Device {
    start_with_limits_and_shared(label, terminal::Limits::default(), true).await
}

pub(crate) async fn start_with_limits(label: &str, limits: terminal::Limits) -> Device {
    start_with_limits_and_shared(label, limits, false).await
}

pub(crate) async fn start_with_limits_and_shared(
    label: &str,
    limits: terminal::Limits,
    shared: bool,
) -> Device {
    let dir = TempDir::new(label);
    let install = dir.join("install");
    let data = dir.join("data");
    let files_root = dir.join("workspace");
    let files_shared_root = shared.then(|| dir.join("shared"));
    for path in [&install, &data, &files_root] {
        fs::create_dir_all(path).expect("the fixture directory is creatable");
    }
    if let Some(shared) = &files_shared_root {
        fs::create_dir_all(shared).expect("the shared fixture directory is creatable");
    }
    relax_approval_policy(&data);
    let token_file = dir.join("token");
    fs::write(&token_file, token_hex()).expect("the token fixture is written");

    let config = Config {
        install,
        data,
        port: 0,
        token_file,
        files_root,
        files_shared_root,
        release_version: None,
        release_sha: None,
        release_channel: None,
        supervised: false,
        hub_origin: None,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        role: crate::config::RoleConfig::default(),
    };
    let store = Store::new(&config.install, &config.data, config.release());
    let (app, browser) = crate::http::router::router_with_limits(&config, store, limits);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    let server = tokio::spawn(async move {
        // Production serves the local router with `ConnectInfo`: the local entry's loopback
        // gate reads the TCP peer, so the fixture must supply it too.
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    Device {
        mcp_url: format!("http://{address}/mcp"),
        config,
        browser,
        _dir: dir,
        _server: server,
    }
}
pub(crate) fn console_server(label: &str) -> (DeviceServer, Config, TempDir) {
    let dir = TempDir::new(label);
    let install = dir.join("install");
    let data = dir.join("data");
    let files_root = dir.join("workspace");
    for path in [&install, &data, &files_root] {
        fs::create_dir_all(path).expect("the fixture directory is creatable");
    }
    relax_approval_policy(&data);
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
        hub_origin: None,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        role: crate::config::RoleConfig::default(),
    };
    let server = DeviceServer::new(&config, terminal::Limits::default());
    (server, config, dir)
}

/// Like [`console_server`] but with the real device-local approval defaults (no policy file): a
/// call to a default `ask_tools` tool creates a pending approval, or answers
/// `approval_unavailable` immediately when no local page is connected. Approval/operator tests
/// boot through this so they exercise the shipped default policy.
pub(crate) fn approval_server(label: &str) -> (DeviceServer, Config, TempDir) {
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
        hub_origin: None,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        role: crate::config::RoleConfig::default(),
    };
    let server = DeviceServer::new(&config, terminal::Limits::default());
    (server, config, dir)
}
pub(crate) fn restart_server(
    label: &str,
    supervised: bool,
) -> (DeviceServer, Arc<AtomicU64>, TempDir) {
    let dir = TempDir::new(label);
    let install = dir.join("install");
    let data = dir.join("data");
    let files_root = dir.join("workspace");
    for path in [&install, &data, &files_root] {
        fs::create_dir_all(path).expect("the fixture directory is creatable");
    }
    relax_approval_policy(&data);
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
        supervised,
        hub_origin: None,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        role: crate::config::RoleConfig::default(),
    };
    let calls = Arc::new(AtomicU64::new(0));
    let recorder = Arc::clone(&calls);
    let server =
        DeviceServer::new(&config, terminal::Limits::default()).with_restart(Arc::new(move || {
            recorder.fetch_add(1, Ordering::SeqCst);
        }));
    (server, calls, dir)
}
pub(crate) async fn host_restart(server: &DeviceServer, id: u64) -> Value {
    let txn = fixture_txn(server);
    server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": "host.restart", "arguments": { "txn": txn } }
            }),
            Caller::Owner,
        )
        .await
}
pub(crate) fn journaled_server(
    label: &str,
) -> (DeviceServer, Config, Arc<summrise_bus::Bus>, TempDir) {
    let (server, config, dir) = console_server(label);
    let bus =
        Arc::new(summrise_bus::Bus::open(config.data.join("journal")).expect("the journal opens"));
    (server.with_bus(Some(Arc::clone(&bus))), config, bus, dir)
}
pub(crate) async fn server_with_plugin(
    label: &str,
) -> (
    DeviceServer,
    Config,
    TempDir,
    Arc<crate::plugins::test_support::ScriptedLauncher>,
    PathBuf,
) {
    let (server, config, dir) = console_server(label);
    let launcher = crate::plugins::test_support::ScriptedLauncher::hello();
    let host = crate::plugins::test_support::host(&dir, Arc::clone(&launcher));
    let source = crate::plugins::test_support::plugin_dir(&dir, "hello");
    host.add(&source).await.expect("the plugin starts");
    (
        server.with_plugins(Arc::new(host)),
        config,
        dir,
        launcher,
        source,
    )
}
