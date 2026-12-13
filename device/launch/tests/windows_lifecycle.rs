//! The Windows lifecycle, against the real binaries (design §4.1, §4.4, §8).
//!
//! The unit tests prove the decisions; this file proves the *effects*: a temp install with a
//! verified `baseline\current\` generation, the launcher supervising the app, the app answering
//! `/api/health` and `/api/state`, a real ConPTY session created, typed at and closed through
//! `/mcp`, a real headless Chrome listed, opened, evaluated, navigated, captured, closed and
//! stopped through the same endpoint, the launcher restoring a deleted binary from `current`, a real
//! update staged by `summrise-device --stage` and applied by the running supervisor, a validly-
//! signed update that cannot serve being rolled back to the running generation, and the lane's
//! signed `release.json` fetched over loopback and applied — with the canary and downgrade documents
//! a stable device must refuse. It then proves the SCM service mode once through `sc.exe`, the
//! product installer's seed/migration and token minting, and the per-install supervisor lock.
//!
//! **A test that needs the SCM or the product service is `#[ignore]`d, not conditionally skipped**
//! (I8): the CI Windows job runs each by exact name with `--ignored`, so deleting the CI step turns
//! the proof red instead of silently green.
//!
//! The update path is the product path (fix design F1/F3/F8): the app writes the canonical staged
//! pair and `swap.request.json`, the supervisor validates it, stops its child, swaps, probes
//! `/api/health` twice and writes `swap.result.json`. `--apply` is operator-only; its override test
//! proves an unhealthy signed candidate is refused before switching, with the remembered digest
//! audited and the flat stopped installation left unchanged.
//!
//! ── THE FIXTURE KEYS, AND WHY THE BUILD, NOT THE TEST, CARRIES THEM ─────────────────────────────
//!
//! Both binaries read keys through `option_env!` at COMPILE time, on purpose: a key a running
//! service could replace would make the signature check optional. So the test cannot inject a key
//! into a shipped binary — it has to be built with one. The two pairs below are RFC 8032's test
//! vectors 1 and 2, which are publicly documented, are nobody's release key, and are the only keys
//! this file ever signs with. They are **different keys on purpose (C1)**: the launcher key owns the
//! seed sidecar and the baseline pair; the release key owns release documents and the staged update
//! sidecar the app writes from one. The contract is:
//!
//!   * the CI Windows job builds with `SUMMRISE_LAUNCHER_PUBKEY` set to
//!     [`FIXTURE_LAUNCHER_PUBKEY_HEX`] and `SUMMRISE_RELEASE_PUBKEY` set to
//!     [`FIXTURE_RELEASE_PUBKEY_HEX`], then runs this file;
//!   * the launcher's embedded launcher key has a public const, so it is compared directly;
//!   * the device has no such const (it is a binary), so its release key is compared by BEHAVIOUR:
//!     [`require_fixture_key`] makes it verify a release-key signature, and the lifecycle then
//!     stages and applies a release-key-signed release end to end. A build with another key fails at
//!     the first signature check, and a build with no key fails by name.
//!
//! No fixture is optional: a missing key or a missing binary is a panic with a message, because a
//! green run that skipped the product is the one result this repository refuses.
//!
//! ── WHAT THIS FILE DOES NOT COVER ───────────────────────────────────────────────────────────────
//!
//! The browser lane's shutdown proof is the test's, not the MCP surface's: `browser.list` is lazy
//! by design (a call after `shutdown` starts a second Chrome), and no verb exposes the pid. The
//! lane therefore reads the `chrome.exe` command lines with `Get-CimInstance` and requires every
//! process naming the fixture's unique profile directory to be gone. A real SCM *restart* after a
//! supervisor crash is not triggered here (the restart policy is read back with `sc qfailure`
//! instead): forcing it would mean crashing the SCM's own service under the runner. The swap's
//! time-of-check/time-of-use re-hash and the path-injection refusals are unit tests in the crates.

#![cfg(windows)]

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed25519_dalek::{Signer, SigningKey};
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::ServiceExt;
use serde_json::{json, Value};

use summrise_core::manifest::Manifest;
use summrise_core::{SessionKind, State, VerdictOutcome, SCHEMA_VERSION};
use summrise_launch::{
    app_exe, app_pid_file, baseline_dir, baseline_exe, baseline_sidecar, ensure_baseline, flat_exe,
    flat_sidecar, generation_exe, generation_sidecar, hex_encode, install_token, load_sidecar,
    save_sidecar, sha256_bytes, sha256_file, staged_exe, staged_sidecar, swap_request, swap_result,
    BaselineInstall, Sidecar, SigError, SwapOutcome, SwapResult, LAUNCHER_PUBKEY_HEX, PREVIOUS_DIR,
};

#[path = "windows_lifecycle/apply_override.rs"]
mod apply_override;
#[path = "windows_lifecycle/browser.rs"]
mod browser;
#[path = "windows_lifecycle/common/mod.rs"]
mod common;
#[path = "windows_lifecycle/conpty.rs"]
mod conpty;
#[path = "windows_lifecycle/install_lifecycle.rs"]
mod install_lifecycle;
#[path = "windows_lifecycle/install_service.rs"]
mod install_service;
#[path = "windows_lifecycle/installer.rs"]
mod installer;
#[path = "windows_lifecycle/mcp_files.rs"]
mod mcp_files;
#[path = "windows_lifecycle/release_lane.rs"]
mod release_lane;
#[path = "windows_lifecycle/second_supervisor.rs"]
mod second_supervisor;
#[path = "windows_lifecycle/service_mode.rs"]
mod service_mode;
#[path = "windows_lifecycle/unkeyed_build.rs"]
mod unkeyed_build;

use browser::mcp_browser_round_trip;
pub(crate) use common::*;
use conpty::{assert_audited, audit_lines, call_arguments, mcp_conpty_round_trip, tool_json};
use mcp_files::mcp_files_round_trip;
