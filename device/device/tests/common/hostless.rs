//! Real-process hostless fixture: plain `summrise-device` nodes on a real broker + relay mesh,
//! with no legacy `EntryMode::GroupHost` hub and no control store.
//!
//! Each process boots as a normal local device (`--install`, `--data`, `--port`, `--mesh-broker`,
//! `--mesh-relay`), so `http::serve` installs the hostless group node from
//! `<data>/group-hostless/v1/` and slice 3's direct-MCP hooks. The fixture seeds only the data a
//! real device would have after install: an install token (`<data>/token`), a private identity key
//! (`<data>/identity.key`, 0600, the mesh peer id is its public key) and a workspace directory.
//! No `group-client.json`, no `role.json`, no control role and no hub entry port are seeded, so
//! there is no host anywhere in the cluster: membership is hostless from the first `create`.
//!
//! The in-process broker and relay are real (`summrise_mesh::broker::Broker` /
//! `RelayServer`), the mesh sessions are real QUIC/pinned peer sessions between the processes,
//! and the page/fleet HTTP calls are made against each process's loopback listener.

use super::{
    assert_binary_pin, command, distinct_free_port, hex, log_text, now_ms, public_hex,
    spawn_logged, start_broker, start_relay, wait_for_broker_health, write_private, HttpResponse,
    TempDir, START_TIMEOUT,
};
use std::fs;
use std::path::PathBuf;
use std::process::Child;
use std::time::{Duration, Instant};

/// One real device process in the hostless cluster.
pub struct HostlessNode {
    pub label: &'static str,
    /// Mesh peer id (the public key of `identity.key`).
    pub id: String,
    pub data: PathBuf,
    pub install: PathBuf,
    pub url: String,
    pub port: u16,
    pub logs: PathBuf,
    relay_addr: std::net::SocketAddr,
    child: Option<Child>,
}

impl HostlessNode {
    /// The hostless store directory (`<data>/group-hostless/v1`).
    pub fn store_dir(&self) -> PathBuf {
        self.data.join("group-hostless").join("v1")
    }

    /// `true` while the process is running.
    pub fn is_running(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }

    /// This node's log text (stdout + stderr) for failure messages.
    pub fn log_text(&self) -> String {
        log_text(&self.logs, self.label)
    }
}

impl Drop for HostlessNode {
    fn drop(&mut self) {
        // Also runs when a panic unwinds `HostlessCluster::start` before the cluster value exists,
        // so a failed start leaves no orphan process behind.
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A cluster of real hostless device processes sharing one real broker and relay.
pub struct HostlessCluster {
    pub dir: TempDir,
    pub client: reqwest::Client,
    pub broker_url: String,
    pub nodes: Vec<HostlessNode>,
    broker_task: tokio::task::JoinHandle<()>,
    relay_task: tokio::task::JoinHandle<()>,
}

impl HostlessCluster {
    /// Start one real device process per `(label, identity seed)` and wait until each is healthy,
    /// registered with the broker and serving its hostless node.
    pub async fn start(specs: &[(&'static str, [u8; 32])]) -> HostlessCluster {
        // The mesh link is armed only in a build that pins the workspace root key; fail with the
        // rebuild command rather than timing out on an unpinned binary.
        assert_binary_pin();
        let dir = TempDir::new("hostless-e2e");
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .expect("the HTTP client builds");
        let (broker_url, broker_task) = start_broker(&dir).await;
        wait_for_broker_health(&client, &broker_url).await;
        let (relay_addr, relay_task) = start_relay().await;

        let mut nodes = Vec::new();
        let mut used_ports = Vec::new();
        for (label, seed) in specs {
            let data = dir.join(format!("{label}/data"));
            let install = dir.join(format!("{label}/install"));
            let logs = dir.join(format!("logs/{label}"));
            for path in [&data, &install, &logs] {
                fs::create_dir_all(path).expect("the fixture directory is creatable");
            }
            fs::create_dir_all(data.join("workspace")).expect("the fixture workspace is creatable");
            write_private(&data.join("token"), &format!("{}\n", hex(&[0x61; 32])));
            write_private(&data.join("identity.key"), &format!("{}\n", hex(seed)));
            let port = distinct_free_port(&used_ports);
            used_ports.push(port);
            let node = HostlessNode {
                label,
                id: public_hex(seed),
                data,
                install,
                url: format!("http://127.0.0.1:{port}"),
                port,
                logs,
                relay_addr,
                child: None,
            };
            let mut node = node;
            node.child = Some(spawn_node(&node, &broker_url, relay_addr));
            wait_node_ready(&client, &mut node, &broker_url).await;
            nodes.push(node);
        }
        HostlessCluster {
            dir,
            client,
            broker_url,
            nodes,
            broker_task,
            relay_task,
        }
    }

    pub fn node(&self, label: &str) -> &HostlessNode {
        self.nodes
            .iter()
            .find(|node| node.label == label)
            .unwrap_or_else(|| panic!("no node {label} in the hostless cluster"))
    }

    pub fn node_mut(&mut self, label: &str) -> &mut HostlessNode {
        self.nodes
            .iter_mut()
            .find(|node| node.label == label)
            .unwrap_or_else(|| panic!("no node {label} in the hostless cluster"))
    }

    /// Every node's log text (stdout + stderr), for failure messages.
    pub fn all_logs(&self) -> String {
        self.nodes
            .iter()
            .map(|node| node.log_text())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Kill one process and wait for it to exit (the peer stays a member in the signed snapshot).
    pub fn stop(&mut self, label: &str) {
        let node = self.node_mut(label);
        if let Some(mut child) = node.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Restart a stopped node from the same data directory and port, as a real reboot would, and
    /// wait until it is healthy, mesh-registered and serving its persisted hostless state. The
    /// transport candidate cache starts empty again (a cold process).
    pub async fn restart(&mut self, label: &str) {
        let broker_url = self.broker_url.clone();
        let relay = self.relay_addr();
        let client = self.client.clone();
        let node = self.node_mut(label);
        if node.child.is_some() {
            panic!("restart({label}) called while the process is still running");
        }
        node.child = Some(spawn_node(node, &broker_url, relay));
        wait_node_ready(&client, node, &broker_url).await;
    }

    fn relay_addr(&self) -> std::net::SocketAddr {
        self.nodes
            .first()
            .map(|node| node.relay_addr)
            .expect("the cluster has at least one node")
    }

    async fn request(
        &self,
        label: &str,
        method: reqwest::Method,
        path: &str,
        headers: &[(&str, String)],
        body: Option<&serde_json::Value>,
    ) -> HttpResponse {
        let node = self.node(label);
        let url = format!("{}{path}", node.url);
        let mut request = self.client.request(method, &url);
        request = request.header("origin", node.url.clone());
        for (name, value) in headers {
            request = request.header(*name, value.as_str());
        }
        if let Some(body) = body {
            request = request
                .header("content-type", "application/json")
                .header("accept", "application/json")
                .body(body.to_string());
        }
        let response = request
            .send()
            .await
            .unwrap_or_else(|error| panic!("{label} {path} request failed: {error}"));
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response
            .bytes()
            .await
            .unwrap_or_else(|error| panic!("{label} {path} body failed: {error}"));
        HttpResponse {
            status,
            headers,
            body: bytes.to_vec(),
        }
    }

    /// `GET path` on a node's loopback listener (with the same-origin `Origin` header).
    pub async fn get(&self, label: &str, path: &str) -> HttpResponse {
        self.request(label, reqwest::Method::GET, path, &[], None)
            .await
    }

    /// `POST path` JSON on a node's loopback listener (with the same-origin `Origin` header).
    pub async fn post(&self, label: &str, path: &str, body: &serde_json::Value) -> HttpResponse {
        self.request(label, reqwest::Method::POST, path, &[], Some(body))
            .await
    }

    /// `POST /mcp/all` JSON-RPC with a fleet bearer token and NO identity headers (the hard-contract
    /// refusal test).
    pub async fn fleet_anonymous(
        &self,
        label: &str,
        token: &str,
        body: &serde_json::Value,
    ) -> HttpResponse {
        self.request(
            label,
            reqwest::Method::POST,
            "/mcp/all",
            &[("authorization", format!("Bearer {token}"))],
            Some(body),
        )
        .await
    }

    /// `POST /mcp/all` JSON-RPC with a fleet bearer token.
    pub async fn fleet(&self, label: &str, token: &str, body: &serde_json::Value) -> HttpResponse {
        self.request(
            label,
            reqwest::Method::POST,
            "/mcp/all",
            &[
                ("authorization", format!("Bearer {token}")),
                ("x-summrise-client-id", "hostless-e2e".to_owned()),
                ("x-summrise-client-name", "Hostless e2e".to_owned()),
                ("x-summrise-client-version", "0.1.0".to_owned()),
            ],
            Some(body),
        )
        .await
    }
}

impl Drop for HostlessCluster {
    fn drop(&mut self) {
        // Dropping `nodes` kills each process through `HostlessNode::drop`; abort the in-process
        // broker and relay tasks.
        self.broker_task.abort();
        self.relay_task.abort();
    }
}

fn spawn_node(node: &HostlessNode, broker_url: &str, relay_addr: std::net::SocketAddr) -> Child {
    let mut command = command(env!("CARGO_BIN_EXE_summrise-device"));
    command
        .arg("--install")
        .arg(&node.install)
        .arg("--data")
        .arg(&node.data)
        .arg("--port")
        .arg(node.port.to_string())
        .arg("--mesh-broker")
        .arg(broker_url)
        .arg("--mesh-relay")
        .arg(relay_addr.to_string());
    spawn_logged(&mut command, &node.logs, node.label)
}

/// Wait until the process answers `/api/health`, its hostless node reports this identity, and the
/// broker holds its mesh registration.
async fn wait_node_ready(client: &reqwest::Client, node: &mut HostlessNode, broker_url: &str) {
    let deadline = Instant::now() + START_TIMEOUT;
    let health = format!("{}/api/health", node.url);
    let status = format!("{}/api/group/status", node.url);
    let lookup = format!("{broker_url}/lookup/{}?now_ms={}", node.id, now_ms());
    let mut healthy = false;
    let mut hostless = false;
    let mut registered = false;
    loop {
        if let Some(child) = node.child.as_mut() {
            if let Ok(Some(exit)) = child.try_wait() {
                panic!(
                    "the {} process exited with {exit} before it was ready; logs:\n{}",
                    node.label,
                    node.log_text()
                );
            }
        }
        if !healthy {
            if let Ok(response) = client.get(&health).send().await {
                healthy = response.status().is_success();
            }
        }
        if healthy && !hostless {
            if let Ok(response) = client.get(&status).header("origin", &node.url).send().await {
                if response.status().is_success() {
                    if let Ok(bytes) = response.bytes().await {
                        let body: serde_json::Value =
                            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
                        if body.get("this_device_id").and_then(|v| v.as_str())
                            == Some(node.id.as_str())
                        {
                            hostless = true;
                        }
                    }
                }
            }
        }
        if hostless && !registered {
            if let Ok(response) = client.get(&lookup).send().await {
                registered = response.status().is_success();
            }
        }
        if healthy && hostless && registered {
            return;
        }
        if Instant::now() >= deadline {
            panic!(
                "timed out waiting for the {} node (health={healthy} hostless={hostless} mesh={registered}); logs:\n{}",
                node.label,
                node.log_text()
            );
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
