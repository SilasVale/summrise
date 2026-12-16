//! Real-binary acceptance for `summrise-device --login-link`: the hub's one-time login code is
//! minted lock-free under `<control>/login.code` (hash-only, `0600`, two-minute TTL, no `.bak`)
//! and the ready-to-open entry URL is printed on stdout, with the written path on stderr.
//!
//! Mirrors `ceremony_cli.rs`: drives `env!("CARGO_BIN_EXE_summrise-device")` exactly as the
//! operator does on the hub host, against the role file and workspace the hub already has.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_summrise-device");
const WORKSPACE: &str = "0123456789abcdef0123456789abcdef";
const TTL_MS: u64 = 120_000;

static NEXT: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(0))
        .unwrap_or(0)
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "summrise-login-link-{}-{}-{n}",
            label,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("the fixture directory is creatable");
        TempDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_private(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("the fixture parent directory");
    }
    fs::write(path, text).expect("write fixture file");
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("0600 fixture");
}

/// A hub data dir with the minimal role file and the workspace the hub already hosts.
fn hub_dir(label: &str) -> TempDir {
    let dir = TempDir::new(label);
    write_private(
        &dir.path().join("role.json"),
        r#"{"role":"hub","entry":{"bind":"127.0.0.1:7736","allowed_hosts":["localhost"]},"control":{}}"#,
    );
    write_private(
        &dir.path().join("control/workspace.json"),
        &format!(r#"{{"id":"{WORKSPACE}","name":"Hub"}}"#),
    );
    dir
}

fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("the device binary runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn login_code_path(data: &Path) -> PathBuf {
    data.join("control").join("login.code")
}

/// The 64 lowercase hex code a login link carries; the stdout line must be exactly one link.
fn code_from_link(output: &Output, prefix: &str) -> String {
    let text = stdout(output);
    let line = text.trim_end_matches(['\r', '\n']);
    let code = line
        .strip_prefix(prefix)
        .unwrap_or_else(|| panic!("stdout is the {prefix} link: {text:?}"));
    assert_eq!(code.len(), 64, "a 64-hex code: {line:?}");
    assert!(
        code.chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
        "a 64 lowercase hex code: {line:?}"
    );
    code.to_owned()
}

fn read_login_code(data: &Path) -> Value {
    serde_json::from_slice(&fs::read(login_code_path(data)).expect("login.code"))
        .expect("login.code is JSON")
}

fn sha256_hex(text: &str) -> String {
    summrise_control::hash::sha256_hex(text.as_bytes())
}

#[test]
fn a_hub_mints_a_two_minute_login_link_for_the_entry_origin() {
    let dir = hub_dir("mint");
    let before = now_ms();
    let output = run(&[
        "--login-link",
        "https://console.example",
        "--data",
        dir.path().to_str().expect("utf8 path"),
    ]);
    let after = now_ms();
    assert!(
        output.status.success(),
        "exit 0, stderr: {}",
        stderr(&output)
    );
    let code = code_from_link(&output, "https://console.example?code=");

    let expected_stderr = format!(
        "summrise-device: wrote {} (valid two minutes)",
        login_code_path(dir.path()).display()
    );
    let err = stderr(&output);
    assert!(
        err.contains(&expected_stderr),
        "stderr names the written file: {err:?}"
    );

    let path = login_code_path(dir.path());
    let stored = read_login_code(dir.path());
    assert_eq!(stored["code_hash"], json!(sha256_hex(&code)));
    assert_eq!(stored["workspace"], json!(WORKSPACE));
    let expires = stored["expires_at_ms"]
        .as_u64()
        .expect("expires_at_ms is an integer");
    assert!(
        expires >= before + TTL_MS && expires <= after + TTL_MS,
        "expires at now + 120_000 ms (before {before}, after {after}, got {expires})"
    );
    assert!(
        stored.get("code").is_none(),
        "the plaintext code is never stored: {stored}"
    );
    let text = fs::read_to_string(&path).expect("login.code text");
    assert!(!text.contains(&code), "the plaintext code is never on disk");

    let mode = fs::metadata(&path)
        .expect("login.code metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "login.code is owner-only");

    // Only login.code and the workspace: no `.bak`, no temporary file, and never the legacy
    // console path at the data root.
    let mut names: Vec<String> = fs::read_dir(dir.path().join("control"))
        .expect("the control dir")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["login.code".to_owned(), "workspace.json".to_owned()],
        "only the waiting code and the workspace: {names:?}"
    );
    assert!(
        !dir.path().join("login.code").exists(),
        "the hub CLI never writes <data>/login.code"
    );
}

#[test]
fn an_origin_that_already_has_a_query_gets_an_ampersand_separator() {
    let dir = hub_dir("ampersand");
    let output = run(&[
        "--login-link",
        "https://console.example/?tenant=1",
        "--data",
        dir.path().to_str().expect("utf8 path"),
    ]);
    assert!(
        output.status.success(),
        "exit 0, stderr: {}",
        stderr(&output)
    );
    let code = code_from_link(&output, "https://console.example/?tenant=1&code=");
    let stored = read_login_code(dir.path());
    assert_eq!(stored["code_hash"], json!(sha256_hex(&code)));
    assert_eq!(stored["workspace"], json!(WORKSPACE));
}

#[test]
fn a_second_link_replaces_the_first_wait() {
    let dir = hub_dir("replace");
    let data = dir.path().to_str().expect("utf8 path");
    let first = run(&["--login-link", "https://console.example", "--data", data]);
    assert!(first.status.success(), "{}", stderr(&first));
    let first_code = code_from_link(&first, "https://console.example?code=");

    let second = run(&["--login-link", "https://console.example", "--data", data]);
    assert!(second.status.success(), "{}", stderr(&second));
    let second_code = code_from_link(&second, "https://console.example?code=");
    assert_ne!(first_code, second_code, "a fresh code is minted");

    let stored = read_login_code(dir.path());
    assert_eq!(stored["code_hash"], json!(sha256_hex(&second_code)));
    assert_ne!(
        stored["code_hash"],
        json!(sha256_hex(&first_code)),
        "the first waiting code is replaced, not kept"
    );
    let waiting = fs::read_dir(dir.path().join("control"))
        .expect("the control dir")
        .filter(|entry| {
            entry
                .as_ref()
                .is_ok_and(|entry| entry.file_name() == "login.code")
        })
        .count();
    assert_eq!(waiting, 1, "one waiting code at a time");
}

#[test]
fn a_node_role_is_refused_and_writes_nothing() {
    let dir = TempDir::new("node");
    let data = dir.path().to_str().expect("utf8 path");
    let output = run(&["--login-link", "https://console.example", "--data", data]);
    assert_eq!(output.status.code(), Some(2), "exit 2: {}", stderr(&output));
    let err = stderr(&output);
    assert!(
        err.contains("requires the hub role"),
        "stderr names the hub role: {err:?}"
    );
    assert!(err.contains("role.json"), "stderr names role.json: {err:?}");
    assert!(!login_code_path(dir.path()).exists());
    assert!(
        !dir.path().join("control").exists(),
        "a refused role writes nothing at all"
    );

    write_private(&dir.path().join("role.json"), r#"{"role":"node"}"#);
    let output = run(&["--login-link", "https://console.example", "--data", data]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("requires the hub role"),
        "an explicit node role is refused the same way: {:?}",
        stderr(&output)
    );
    assert!(!login_code_path(dir.path()).exists());
}

#[test]
fn missing_or_malformed_arguments_exit_two() {
    let dir = hub_dir("usage");
    let data = dir.path().to_str().expect("utf8 path");
    let cases: Vec<Vec<&str>> = vec![
        vec!["--login-link"],
        vec!["--login-link", "--data", data],
        vec!["--login-link", "https://console.example"],
        vec!["--login-link", "console.example", "--data", data],
        vec![
            "--login-link",
            "https://console.example",
            "--data",
            data,
            "--bogus",
        ],
        vec![
            "--login-link",
            "https://console.example",
            "--data",
            data,
            "extra",
        ],
        vec![
            "--login-link",
            "https://console.example",
            "--role",
            "hub",
            "--data",
            data,
        ],
    ];
    for args in cases {
        let output = run(&args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?}: exit 2, stderr: {:?}",
            stderr(&output)
        );
        let err = stderr(&output);
        assert!(
            err.contains("--login-link"),
            "{args:?}: usage on stderr: {err:?}"
        );
        assert!(
            stdout(&output).is_empty(),
            "{args:?}: nothing on stdout: {:?}",
            stdout(&output)
        );
        assert!(
            !login_code_path(dir.path()).exists(),
            "{args:?}: nothing written"
        );
    }
}

#[test]
fn a_hub_without_a_control_workspace_is_refused_without_writing() {
    let dir = TempDir::new("no-workspace");
    write_private(
        &dir.path().join("role.json"),
        r#"{"role":"hub","entry":{"bind":"127.0.0.1:7736","allowed_hosts":["localhost"]},"control":{}}"#,
    );
    let output = run(&[
        "--login-link",
        "https://console.example",
        "--data",
        dir.path().to_str().expect("utf8 path"),
    ]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    let err = stderr(&output);
    assert!(
        err.contains("no control workspace at"),
        "stderr names the missing workspace: {err:?}"
    );
    assert!(
        err.contains("--designate-hub"),
        "stderr names the next step: {err:?}"
    );
    assert!(stdout(&output).is_empty());
    assert!(!login_code_path(dir.path()).exists());
}
