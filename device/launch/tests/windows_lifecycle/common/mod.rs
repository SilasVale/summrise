//! The shared foundation of the windows_lifecycle tests: constants, fixtures and helpers.
//!
//! The import preamble the whole suite reads through `super::*` lives here, so the crate root
//! keeps only its docs, the Windows gate and the module wiring.

pub(crate) use std::ffi::OsString;
pub(crate) use std::fs::{self, File};
pub(crate) use std::io::{self, Read, Write};
pub(crate) use std::net::{SocketAddr, TcpListener, TcpStream};
pub(crate) use std::path::{Path, PathBuf};
pub(crate) use std::process::{Child, Command, ExitStatus, Output, Stdio};
pub(crate) use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
pub(crate) use std::sync::Arc;
pub(crate) use std::time::{Duration, Instant};

pub(crate) use ed25519_dalek::{Signer, SigningKey};
pub(crate) use rmcp::model::{CallToolRequestParams, CallToolResult};
pub(crate) use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
pub(crate) use rmcp::transport::StreamableHttpClientTransport;
pub(crate) use rmcp::ServiceExt;
pub(crate) use serde_json::{json, Value};

pub(crate) use summrise_core::manifest::Manifest;
pub(crate) use summrise_core::{SessionKind, State, VerdictOutcome, SCHEMA_VERSION};
pub(crate) use summrise_launch::{
    app_exe, app_pid_file, baseline_dir, baseline_exe, baseline_sidecar, ensure_baseline, flat_exe,
    flat_sidecar, generation_exe, generation_sidecar, hex_encode, install_token, load_sidecar,
    save_sidecar, sha256_bytes, sha256_file, staged_exe, staged_sidecar, swap_request, swap_result,
    BaselineInstall, Sidecar, SigError, SwapOutcome, SwapResult, LAUNCHER_PUBKEY_HEX, PREVIOUS_DIR,
};

mod fixture;
mod fixture_key;
mod http;
mod paths;
mod release_server;
mod scm;

pub(crate) use fixture::*;
pub(crate) use fixture_key::*;
pub(crate) use http::*;
pub(crate) use paths::*;
pub(crate) use release_server::*;
pub(crate) use scm::*;

/// The transport config the lifecycle's `/mcp` client uses: the install token as its bearer and
/// the v2.2.16 AI hard-contract identity headers a product client sends on every request. The test
/// drives the installed app's real `/mcp` door, so the role's identity is what the role requires.
pub(crate) fn mcp_client_config(url: String, token: String) -> StreamableHttpClientTransportConfig {
    let mut headers = std::collections::HashMap::new();
    for (name, value) in [
        ("x-summrise-client-id", "windows-lifecycle"),
        ("x-summrise-client-name", "Summrise Windows lifecycle test"),
        ("x-summrise-client-version", "2.2.16"),
    ] {
        headers.insert(
            ::http::HeaderName::from_static(name),
            ::http::HeaderValue::from_static(value),
        );
    }
    StreamableHttpClientTransportConfig::with_uri(url)
        .auth_header(token)
        .custom_headers(headers)
}

/// The SCM service `sc.exe` creates for the one service-mode proof. Deliberately NOT
/// `SummriseLaunch`: that name belongs to the product's installer, and this test proves that a
/// service registered by something else can still run `summrise-launch service`.
pub(crate) const SERVICE_TEST_NAME: &str = "SummriseDeviceTest";

/// The service name the product installer registers. It is the launcher's fixed name; the test
/// spells it once so `sc qfailure` queries the same service the installer configured.
pub(crate) const SERVICE_NAME_FOR_PRODUCT: &str = "SummriseLaunch";

/// RFC 8032 §7.1 test vector 1's seed — the **launcher** key: the seed sidecar and the baseline pair.
pub(crate) const FIXTURE_LAUNCHER_SEED_HEX: &str =
    "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
/// The public half of [`FIXTURE_LAUNCHER_SEED_HEX`]; CI compiles it into the launcher as
/// `SUMMRISE_LAUNCHER_PUBKEY`.
pub(crate) const FIXTURE_LAUNCHER_PUBKEY_HEX: &str =
    "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";

/// RFC 8032 §7.1 test vector 2's seed — the **release** key: release documents and the staged
/// sidecar the app writes from one. Deliberately a different key from the launcher's: using one key
/// for both was how C1 hid.
pub(crate) const FIXTURE_RELEASE_SEED_HEX: &str =
    "4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb";
/// The public half of [`FIXTURE_RELEASE_SEED_HEX`]; CI compiles it into the device and the launcher
/// as `SUMMRISE_RELEASE_PUBKEY`.
pub(crate) const FIXTURE_RELEASE_PUBKEY_HEX: &str =
    "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";

/// The version of the installed baseline generation, and the version the launcher passes to the app.
pub(crate) const BASELINE_VERSION: &str = "0.1.0";
/// The version of the update that must apply.
pub(crate) const UPDATED_VERSION: &str = "0.2.0";
/// The version of the validly-signed artifact (`cmd.exe`) that cannot serve and must roll back.
pub(crate) const ROLLBACK_VERSION: &str = "0.3.0";
/// The version a signed release document names, and the lane must apply end to end.
pub(crate) const RELEASE_VERSION: &str = "0.4.0";
/// The version on the channel a stable device must not install, even when it is signed.
pub(crate) const CANARY_VERSION: &str = "0.5.0";
/// The version below the installed release: a signed, stable document that is still a downgrade.
pub(crate) const DOWNGRADE_VERSION: &str = "0.3.0";

/// How long a freshly started launcher may take to bring the app's health endpoint up. The
/// supervisor itself allows 10 s per probe; this leaves room for the port to be released.
pub(crate) const HEALTH_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a stopped launcher may take to take its app child with it.
pub(crate) const CHILD_STOP_TIMEOUT: Duration = Duration::from_secs(15);

/// The line the ConPTY lane types into a real console. It has to reach the console at least twice:
/// the console echoes the typed command once and prints the command's output once (see
/// [`conpty::console_printed`]).
pub(crate) const CONPTY_MARKER: &str = "SUMMRISE_CONPTY_OK";
/// How long a fresh console gets to run the typed command and print its output.
pub(crate) const CONPTY_TIMEOUT: Duration = Duration::from_secs(20);
/// How often the ConPTY lane polls the console's output while it waits for the marker.
pub(crate) const CONPTY_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// The title the browser lane loads in a `data:` document and reads back through `browser.eval`.
pub(crate) const BROWSER_TITLE: &str = "SUMMRISE_CDP_OK";
/// How long a closed tab may remain in `browser.list`; Chrome's target list lags a close a moment.
pub(crate) const BROWSER_CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a stopped browser's processes get to exit before the lane calls them leftovers.
pub(crate) const BROWSER_STOP_TIMEOUT: Duration = Duration::from_secs(15);

/// The conventional Windows Chrome installs this lane is willing to test the browser capability
/// with. The product itself no longer discovers system browsers: the fixture resolves one of these
/// (or `SUMMRISE_CHROME`) and hands it to the launcher explicitly, and the browser lane panics with
/// this list when none exists so a browserless runner fails by name rather than skipping.
pub(crate) const WIN_CHROME_CANDIDATES: &[&str] = &[
    r"C:\Program Files\Google\Chrome\Application\chrome.exe",
    r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
];

/// The executable the fixture gives the launcher as `SUMMRISE_CHROME` for the browser lane:
/// `SUMMRISE_CHROME` when it names a file, else the first conventional Windows install present.
/// `None` leaves the variable unset; the browser lane then fails by name with the searched list.
pub(crate) fn resolved_chrome() -> Option<PathBuf> {
    if let Some(configured) = std::env::var_os("SUMMRISE_CHROME").map(PathBuf::from) {
        if configured.is_file() {
            return Some(configured);
        }
    }
    WIN_CHROME_CANDIDATES
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

pub(crate) static NEXT: AtomicU32 = AtomicU32::new(0);
