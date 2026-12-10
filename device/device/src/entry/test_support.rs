//! Shared fixtures for the entry door's tests: the committed TLS leaf, a door started on an
//! ephemeral port, and a small HTTPS client that trusts the fixture.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use rustls::pki_types::ServerName;
use rustls::RootCertStore;
use summrise_console_page::StaticPage;
use summrise_mesh::Identity;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio_rustls::TlsConnector;

use super::door::{self, DoorState, EntryDoor};
use super::tls;
use super::EntryConfig;
use crate::config::Config;

/// The committed test leaf, as a chain (leaf first, then its CA).
pub(crate) const FIXTURE_LEAF: &[u8] = include_bytes!("../../tests/fixtures/entry-tls/leaf.pem");
/// The committed test key.
pub(crate) const FIXTURE_KEY: &[u8] = include_bytes!("../../tests/fixtures/entry-tls/leaf-key.pem");

/// SHA-256 of the fixture leaf's SubjectPublicKeyInfo, computed independently:
/// `openssl x509 -in leaf.pem -pubkey -noout | openssl pkey -pubin -outform der | sha256sum`.
pub(crate) const FIXTURE_SPKI_SHA256: &str =
    "d11b1df4d305b0f8f69bc9db1e0bab9ea29fb2c297c2fecd69e25f5c86eb78ee";

/// A private key that does not belong to the fixture leaf (a second P-256 key).
pub(crate) const OTHER_KEY: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg1oB+/A+Jl9ybB3bJ
LF5i0Lpolovf3tRVbsHv3+gpTkKhRANCAATpYZF7Gzxw32o261DTgYZoY1ntIgg6
P6DrdlKAMFK7An2s7EUHkbkLYjgyryvGFHrKZ+wDPq5BOEKFMmBpFH1L
-----END PRIVATE KEY-----
";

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

/// Write the committed chain and key into `dir`, returning both paths.
pub(crate) fn write_fixtures(dir: &Path) -> (PathBuf, PathBuf) {
    let cert = dir.join("leaf.pem");
    let key = dir.join("leaf-key.pem");
    std::fs::write(&cert, FIXTURE_LEAF).expect("the fixture certificate");
    std::fs::write(&key, FIXTURE_KEY).expect("the fixture key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The key is a credential: the door refuses a file others can read.
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600))
            .expect("the fixture key's mode");
    }
    #[cfg(windows)]
    {
        // A fresh temp file inherits the runner user's DACL, which winsec::verify refuses:
        // only a DACL of SYSTEM + Administrators passes the door's key check on Windows.
        summrise_winsec::protect_file(&key).expect("the fixture key is protected");
        summrise_winsec::protect_file(&cert).expect("the fixture certificate is protected");
    }
    (cert, key)
}

/// A complete device configuration for the door tests.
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
        entry: EntryConfig::default(),
    }
}

/// A door running on an ephemeral loopback port.
pub(crate) struct StartedDoor {
    pub(crate) address: SocketAddr,
    pub(crate) identity: Identity,
    /// Kept alive for the test's duration; dropping it stops the listener.
    _door: EntryDoor,
}

/// Start the real public door with the fixture certificate.
pub(crate) async fn start() -> StartedDoor {
    let dir = temp_dir("door");
    let identity = crate::identity::load_or_mint(&dir).expect("a device identity");
    let (cert, key) = write_fixtures(&dir);
    let tls = tls::load(&cert, &key).expect("the fixture TLS");
    let state = DoorState {
        page: Arc::new(StaticPage::new("", "")),
        identity: Arc::new(identity.clone()),
        spki_sha256: tls.spki_sha256,
        allowed_hosts: Arc::new(vec!["localhost".to_owned()]),
        trusted_proxy: None,
        version: Arc::from("test"),
        started: std::time::Instant::now(),
        browser: None,
        auth: None,
    };
    let door = door::serve(
        "127.0.0.1:0".parse().expect("an address"),
        tls.config,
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
        page: Arc::new(StaticPage::new("", "")),
        identity: Arc::new(identity),
        spki_sha256: [0; 32],
        allowed_hosts: Arc::new(vec!["localhost".to_owned()]),
        trusted_proxy: None,
        version: Arc::from("test"),
        started: std::time::Instant::now(),
        browser: None,
        auth: None,
    }
}

/// The TLS client configuration: the fixture chain is the only root.
fn client_config() -> rustls::ClientConfig {
    let mut roots = RootCertStore::empty();
    for certificate in rustls_pemfile::certs(&mut &FIXTURE_LEAF[..]) {
        roots
            .add(certificate.expect("a fixture certificate"))
            .expect("a fixture root");
    }
    rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth()
}

/// One raw HTTPS exchange: send `request`, read until the server closes, as bytes.
///
/// Every request the tests send carries `connection: close`, so the read ends with the response.
pub(crate) async fn https_raw(address: SocketAddr, request: &str) -> Vec<u8> {
    let connector = TlsConnector::from(Arc::new(client_config()));
    let tcp = tokio::net::TcpStream::connect(address)
        .await
        .expect("the door accepts");
    let server_name = ServerName::try_from("localhost").expect("a DNS name");
    let mut tls = connector
        .connect(server_name, tcp)
        .await
        .expect("the fixture certificate verifies");
    tls.write_all(request.as_bytes())
        .await
        .expect("the request is written");
    let mut answer = Vec::new();
    tls.read_to_end(&mut answer)
        .await
        .expect("the answer is read");
    answer
}

/// One raw HTTPS exchange, as text. The binary asset routes need [`https_raw`].
pub(crate) async fn https(address: SocketAddr, request: &str) -> String {
    String::from_utf8(https_raw(address, request).await).expect("HTTP is ASCII")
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
