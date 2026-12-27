//! Real shell entry points with loopback HTTP and the release crate's signer/verifier.
//! Breaks caught: trusting changed bytes, falling back on non-404, claiming trust without a key,
//! signing before the last setup mutation, and silently omitting a required installer.
#![cfg(unix)]

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ed25519_dalek::SigningKey;

const VERSION: &str = "2.0.987";
const QUALIFIED: &str = "/SummriseSetup-2.0.987-canary.exe";
const LEGACY: &str = "/SummriseSetup-2.0.987.exe";
const SETUP: &[u8] = b"fixture setup bytes (not an actual Windows installer)";

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "summrise installer pipeline {} {}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone)]
struct Reply {
    status: u16,
    body: Vec<u8>,
    declared_length: Option<usize>,
    chunked: bool,
    location: Option<String>,
}
impl Reply {
    fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            body: body.into(),
            declared_length: None,
            chunked: false,
            location: None,
        }
    }
    fn status(status: u16) -> Self {
        Self {
            status,
            ..Self::ok(Vec::new())
        }
    }
}

struct Mirror {
    url: String,
    routes: Arc<Mutex<HashMap<String, Reply>>>,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl Mirror {
    fn new(files: Option<PathBuf>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let routes = Arc::new(Mutex::new(HashMap::<String, Reply>::new()));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (r, seen, stopping) = (routes.clone(), requests.clone(), stop.clone());
        let thread = thread::spawn(move || {
            for stream in listener.incoming() {
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                let mut stream = stream.unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                seen.lock().unwrap().push(path.clone());
                let response = r.lock().unwrap().get(&path).cloned().unwrap_or_else(|| {
                    files
                        .as_ref()
                        .and_then(|root| fs::read(root.join(path.trim_start_matches('/'))).ok())
                        .map(Reply::ok)
                        .unwrap_or_else(|| Reply::status(404))
                });
                let mut header = if response.chunked {
                    format!("HTTP/1.1 {} Fixture\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n", response.status)
                } else {
                    format!(
                        "HTTP/1.1 {} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n",
                        response.status,
                        response.declared_length.unwrap_or(response.body.len())
                    )
                };
                if let Some(location) = response.location {
                    header.push_str(&format!("Location: {location}\r\n"));
                }
                header.push_str("\r\n");
                let _ = stream.write_all(header.as_bytes());
                if response.chunked {
                    let _ = write!(stream, "{:x}\r\n", response.body.len());
                    let _ = stream.write_all(&response.body);
                    let _ = stream.write_all(b"\r\n0\r\n\r\n");
                } else {
                    let _ = stream.write_all(&response.body);
                }
            }
        });
        Self {
            url,
            routes,
            requests,
            stop,
            thread: Some(thread),
        }
    }
    fn set(&self, path: &str, reply: Reply) {
        self.routes.lock().unwrap().insert(path.to_owned(), reply);
    }
    fn saw(&self, path: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.as_str() == path)
            .count()
    }
}
impl Drop for Mirror {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.url.trim_start_matches("http://"));
        self.thread.take().unwrap().join().unwrap();
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn tool() -> &'static str {
    env!("CARGO_BIN_EXE_summrise-release")
}
fn clean(command: &mut Command) -> &mut Command {
    command
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("NO_PROXY", "*")
}
fn text(out: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}
fn expect_code(out: &Output, code: i32) {
    assert_eq!(out.status.code(), Some(code), "{}", text(out));
}
fn run_tool(args: &[&str]) -> Output {
    clean(&mut Command::new(tool()))
        .args(args)
        .output()
        .unwrap()
}
fn write_executable(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}
fn key(dir: &TempDir) -> (PathBuf, String) {
    let path = dir.join("ephemeral launcher seed");
    fs::write(&path, "4d".repeat(32)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let public = SigningKey::from_bytes(&[0x4d; 32])
        .verifying_key()
        .to_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    (path, public)
}
fn sidecar(dir: &TempDir, seed: &Path, bytes: &[u8], version: &str, channel: &str) -> Vec<u8> {
    let artifact = dir.join("artifact to sign.exe");
    let out = dir.join("signed artifact.sidecar.json");
    fs::write(&artifact, bytes).unwrap();
    expect_code(
        &run_tool(&[
            "sidecar",
            "--key-file",
            seed.to_str().unwrap(),
            "--artifact",
            artifact.to_str().unwrap(),
            "--version",
            version,
            "--channel",
            channel,
            "--out",
            out.to_str().unwrap(),
        ]),
        0,
    );
    fs::read(out).unwrap()
}
fn sidecar_path(installer: &str) -> String {
    format!("{}.sidecar.json", installer.strip_suffix(".exe").unwrap())
}

struct Fixture {
    dir: TempDir,
    mirror: Mirror,
    seed: PathBuf,
    public: String,
}
impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new();
        let mirror = Mirror::new(None);
        let (seed, public) = key(&dir);
        let artifact = dir.join("device.exe");
        let document = dir.join("release.json");
        fs::write(&artifact, b"normal device artifact").unwrap();
        expect_code(
            &run_tool(&[
                "sign",
                "--key-file",
                seed.to_str().unwrap(),
                "--artifact",
                artifact.to_str().unwrap(),
                "--version",
                VERSION,
                "--channel",
                "canary",
                "--url",
                &format!("{}/device.exe", mirror.url),
                "--min-version",
                "0.1.0",
                "--out",
                document.to_str().unwrap(),
            ]),
            0,
        );
        mirror.set(
            "/release-canary.json",
            Reply::ok(fs::read(document).unwrap()),
        );
        mirror.set("/device.exe", Reply::ok(b"normal device artifact".to_vec()));
        mirror.set(
            "/summrise-device-2.0.987-canary.sidecar.json",
            Reply::ok(sidecar(
                &dir,
                &seed,
                b"normal device artifact",
                VERSION,
                "canary",
            )),
        );
        Self {
            dir,
            mirror,
            seed,
            public,
        }
    }
    fn setup(&self, path: &str, bytes: &[u8]) {
        self.mirror.set(path, Reply::ok(bytes.to_vec()));
        self.mirror.set(
            &sidecar_path(path),
            Reply::ok(sidecar(&self.dir, &self.seed, bytes, VERSION, "canary")),
        );
    }
    fn wrapper(&self) -> Command {
        let mut cmd = Command::new("/bin/bash");
        clean(&mut cmd)
            .env("TMPDIR", &self.dir.0)
            .arg(repo().join("scripts/verify-release.sh"))
            .arg(VERSION)
            .arg("--mirror")
            .arg(&self.mirror.url);
        cmd
    }
    fn trusted(&self) -> Command {
        let mut cmd = self.wrapper();
        cmd.args(["--installer-pubkey", &self.public, "--release-tool", tool()]);
        cmd
    }
}

// Replace only curl's version output; every HTTP request still uses the actual host curl.
fn with_curl_version(fixture: &Fixture, cmd: &mut Command, version: &str) {
    let bin = fixture.dir.join("curl version tools");
    fs::create_dir_all(&bin).unwrap();
    write_executable(
        &bin.join("curl"),
        r#"#!/bin/bash
if [[ "${1:-}" == -q && "${2:-}" == --version ]]; then
    printf '%s\n' "$CURL_FIXTURE_VERSION"
    exit 0
fi
exec /usr/bin/curl "$@"
"#,
    );
    cmd.env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("CURL_FIXTURE_VERSION", version);
}

#[test]
fn unsupported_or_unparseable_curl_never_fetches_installer_even_without_key() {
    for version in [
        "curl 7.88.1 (fixture)",
        "curl 8.3.0 (fixture)",
        "unknown curl build",
        "curl 8.4.bad (fixture)",
    ] {
        for trusted in [false, true] {
            let fixture = Fixture::new();
            fixture.setup(QUALIFIED, SETUP);
            fixture.setup(LEGACY, SETUP);
            let mut command = if trusted {
                fixture.trusted()
            } else {
                fixture.wrapper()
            };
            with_curl_version(&fixture, &mut command, version);
            let out = command.output().unwrap();
            expect_code(&out, 1);
            assert!(text(&out).contains("curl 8.4.0"), "{}", text(&out));
            assert_eq!(fixture.mirror.saw(QUALIFIED), 0);
            assert_eq!(fixture.mirror.saw(LEGACY), 0);
            assert_eq!(fixture.mirror.saw(&sidecar_path(QUALIFIED)), 0);
        }
    }
}

#[test]
fn curl_minimum_and_newer_versions_use_real_download_verification() {
    for version in ["curl 8.4.0 (fixture)", "curl 9.0.0 (fixture)"] {
        let fixture = Fixture::new();
        fixture.setup(QUALIFIED, SETUP);
        let mut command = fixture.trusted();
        with_curl_version(&fixture, &mut command, version);
        let out = command.output().unwrap();
        expect_code(&out, 0);
        assert!(text(&out).contains("trusted publisher-signed"));
        assert_eq!(fixture.mirror.saw(QUALIFIED), 1);
        assert_eq!(fixture.mirror.saw(&sidecar_path(QUALIFIED)), 1);
    }
}

#[test]
fn chunked_oversize_sidecar_is_rejected_by_actual_curl() {
    let fixture = Fixture::new();
    fixture.setup(QUALIFIED, SETUP);
    fixture.setup(LEGACY, SETUP);
    fixture.mirror.set(
        &sidecar_path(QUALIFIED),
        Reply {
            chunked: true,
            ..Reply::ok(vec![b' '; 65537])
        },
    );
    let out = fixture.trusted().output().unwrap();
    expect_code(&out, 1);
    assert!(
        text(&out).contains("cannot download SummriseSetup-2.0.987-canary.sidecar.json"),
        "{}",
        text(&out)
    );
    assert_eq!(fixture.mirror.saw(LEGACY), 0);
}

#[test]
fn required_mode_needs_a_caller_key_before_fetching() {
    let fixture = Fixture::new();
    let out = fixture
        .wrapper()
        .args(["--require-installer", "--release-tool", tool()])
        .output()
        .unwrap();
    expect_code(&out, 2);
    assert!(text(&out).contains("--installer-pubkey"), "{}", text(&out));
    assert_eq!(fixture.mirror.saw("/release-canary.json"), 0);
}

#[test]
fn required_mode_needs_a_working_tool_before_fetching() {
    let fixture = Fixture::new();
    let out = fixture
        .wrapper()
        .args([
            "--require-installer",
            "--installer-pubkey",
            &fixture.public,
            "--release-tool",
            "/missing release tool",
        ])
        .output()
        .unwrap();
    expect_code(&out, 2);
    assert!(text(&out).contains("--release-tool"), "{}", text(&out));
    assert_eq!(fixture.mirror.saw("/release-canary.json"), 0);
}

#[test]
fn qualified_setup_uses_the_real_verifier_with_environment_key_and_space_paths() {
    let fixture = Fixture::new();
    fixture.setup(QUALIFIED, SETUP);
    let copied_tool = fixture.dir.join("release tool with spaces");
    fs::copy(tool(), &copied_tool).unwrap();
    let out = fixture
        .wrapper()
        .env("SUMMRISE_LAUNCHER_PUBKEY", &fixture.public)
        .arg("--release-tool")
        .arg(copied_tool)
        .arg("--require-installer")
        .output()
        .unwrap();
    expect_code(&out, 0);
    assert!(
        text(&out).contains("trusted publisher-signed"),
        "{}",
        text(&out)
    );
    assert_eq!(fixture.mirror.saw(QUALIFIED), 1, "no full-size probes");
    assert_eq!(fixture.mirror.saw(LEGACY), 0);
}

#[test]
fn only_qualified_404_selects_the_matching_legacy_pair() {
    let fixture = Fixture::new();
    fixture.setup(LEGACY, SETUP);
    let out = fixture
        .trusted()
        .arg("--require-installer")
        .output()
        .unwrap();
    expect_code(&out, 0);
    assert!(text(&out).contains("trusted publisher-signed"));
    assert_eq!(fixture.mirror.saw(QUALIFIED), 1);
    assert_eq!(fixture.mirror.saw(LEGACY), 1);
    assert_eq!(fixture.mirror.saw(&sidecar_path(LEGACY)), 1);
    assert_eq!(fixture.mirror.saw(&sidecar_path(QUALIFIED)), 0);
}

#[test]
fn qualified_http_errors_and_redirect_never_select_legacy() {
    for status in [403, 500, 302] {
        let fixture = Fixture::new();
        fixture.setup(LEGACY, SETUP);
        let mut reply = Reply::status(status);
        reply.location = Some(format!("{}{}", fixture.mirror.url, LEGACY));
        fixture.mirror.set(QUALIFIED, reply);
        let out = fixture.trusted().output().unwrap();
        expect_code(&out, 1);
        assert_eq!(
            fixture.mirror.saw(LEGACY),
            0,
            "HTTP {status}: {}",
            text(&out)
        );
    }
}

#[test]
fn qualified_corruption_and_untrusted_metadata_never_select_legacy() {
    for problem in [
        "bytes",
        "signature",
        "version",
        "channel",
        "json",
        "missing-sidecar",
        "device-sidecar",
    ] {
        let fixture = Fixture::new();
        fixture.setup(QUALIFIED, SETUP);
        fixture.setup(LEGACY, SETUP);
        match problem {
            "bytes" => fixture
                .mirror
                .set(QUALIFIED, Reply::ok(b"tampered setup".to_vec())),
            "signature" => {
                let mut value: serde_json::Value = serde_json::from_slice(&sidecar(
                    &fixture.dir,
                    &fixture.seed,
                    SETUP,
                    VERSION,
                    "canary",
                ))
                .unwrap();
                value["signature"] = serde_json::Value::String("00".repeat(64));
                fixture.mirror.set(
                    &sidecar_path(QUALIFIED),
                    Reply::ok(serde_json::to_vec(&value).unwrap()),
                );
            }
            "version" => fixture.mirror.set(
                &sidecar_path(QUALIFIED),
                Reply::ok(sidecar(
                    &fixture.dir,
                    &fixture.seed,
                    SETUP,
                    "2.0.986",
                    "canary",
                )),
            ),
            "channel" => fixture.mirror.set(
                &sidecar_path(QUALIFIED),
                Reply::ok(sidecar(
                    &fixture.dir,
                    &fixture.seed,
                    SETUP,
                    VERSION,
                    "stable",
                )),
            ),
            "json" => fixture
                .mirror
                .set(&sidecar_path(QUALIFIED), Reply::ok(b"{broken".to_vec())),
            "missing-sidecar" => fixture
                .mirror
                .set(&sidecar_path(QUALIFIED), Reply::status(404)),
            "device-sidecar" => fixture.mirror.set(
                &sidecar_path(QUALIFIED),
                Reply::ok(sidecar(
                    &fixture.dir,
                    &fixture.seed,
                    b"normal device artifact",
                    VERSION,
                    "canary",
                )),
            ),
            _ => unreachable!(),
        }
        let out = fixture.trusted().output().unwrap();
        expect_code(&out, 1);
        assert_eq!(fixture.mirror.saw(LEGACY), 0, "{problem}: {}", text(&out));
        assert!(!text(&out).contains("trusted publisher-signed"));
    }
}

#[test]
fn incomplete_or_oversized_downloads_fail_without_fallback() {
    for (is_sidecar, declared, body) in [
        (false, 512 * 1024 * 1024 + 1, Vec::new()),
        (false, SETUP.len() + 30, SETUP.to_vec()),
        (true, 64 * 1024 + 1, vec![b' '; 64 * 1024 + 1]),
        (true, 2000, b"truncated sidecar".to_vec()),
    ] {
        let fixture = Fixture::new();
        fixture.setup(QUALIFIED, SETUP);
        fixture.setup(LEGACY, SETUP);
        let path = if is_sidecar {
            sidecar_path(QUALIFIED)
        } else {
            QUALIFIED.to_owned()
        };
        fixture.mirror.set(
            &path,
            Reply {
                declared_length: Some(declared),
                ..Reply::ok(body)
            },
        );
        let out = fixture.trusted().output().unwrap();
        expect_code(&out, 1);
        assert_eq!(fixture.mirror.saw(LEGACY), 0);
    }
}

#[test]
fn optional_absence_and_no_key_are_honest_partial_checks() {
    let fixture = Fixture::new();
    let out = fixture.trusted().output().unwrap();
    expect_code(&out, 0);
    assert!(text(&out).contains("not served"));
    let required = fixture
        .trusted()
        .arg("--require-installer")
        .output()
        .unwrap();
    expect_code(&required, 1);
    fixture.setup(QUALIFIED, SETUP);
    let no_key = fixture.wrapper().output().unwrap();
    expect_code(&no_key, 0);
    assert!(
        text(&no_key).contains("installer trust was not checked"),
        "{}",
        text(&no_key)
    );
    assert!(!text(&no_key).contains("trusted publisher-signed"));
    assert_eq!(fixture.mirror.saw(&sidecar_path(QUALIFIED)), 0);
}

struct PublishFixture {
    dir: TempDir,
    mirror: Mirror,
    public: String,
    seed: PathBuf,
}
impl PublishFixture {
    fn new(nsis: bool, authenticode: bool) -> Self {
        let dir = TempDir::new();
        for path in [
            "scripts",
            "device/installer",
            "device/console-page/web/src",
            "device/console-page/web/dist",
            "device/release/src/bin",
            "device/release/tests",
            "device/desktop-electron",
            "tools",
            "out",
            "mirror",
            "home",
            "desktop-source/resources",
            "fake-helper",
            // A valid NSIS data directory: makensis in this fixture is a stub, but the publisher
            // refuses to run one whose data directory it cannot find.
            "nsis-data/Stubs",
        ] {
            fs::create_dir_all(dir.join(path)).unwrap();
        }
        for name in [
            "publish-canary.bash",
            "verify-release.sh",
            "build-web.sh",
            "check-console-logic.mjs",
            "stage-release-bundle.py",
        ] {
            fs::copy(
                repo().join("scripts").join(name),
                dir.join("scripts").join(name),
            )
            .unwrap();
        }
        // The stage helper pins the release sources and their sibling Cargo.lock; copy the real
        // files so the mounted bundle records the same kind of pins a release does.
        for rel in [
            "src/verify.rs",
            "src/lib.rs",
            "src/document.rs",
            "src/bin/summrise-release/main.rs",
            "src/bin/summrise-release/commands.rs",
            "tests/cli.rs",
        ] {
            let from = repo().join("device/release").join(rel);
            let to = dir.join("device/release").join(rel);
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::copy(from, to).unwrap();
        }
        fs::create_dir_all(dir.join("device")).unwrap();
        fs::copy(
            repo().join("device/Cargo.lock"),
            dir.join("device/Cargo.lock"),
        )
        .unwrap();
        // The desktop payload is a CLEARLY-LABELLED fake for the rehearsal boundary; it is never a
        // release and publish-canary zips this directory with the same code a real payload uses.
        fs::write(
            dir.join("desktop-source/SummriseDesktop.exe"),
            b"MZ rehearsal fake Electron desktop payload",
        )
        .unwrap();
        fs::write(
            dir.join("desktop-source/resources/app.asar"),
            b"rehearsal fake app.asar",
        )
        .unwrap();
        fs::write(
            dir.join("fake-helper/summrise-helper.exe"),
            b"MZ rehearsal fake helper payload",
        )
        .unwrap();
        let (seed, public) = key(&dir);
        fs::write(dir.join("calls"), b"").unwrap();
        for path in [
            "device/console-page/web/src/fixture-page.html",
            "device/console-page/web/dist/index.html",
            "committed-console.html",
        ] {
            fs::write(dir.join(path), b"fresh console page\n").unwrap();
        }
        // Run the real build-web shell. Only its external tools are fakes: rebuilding changes the
        // fixture HTML, and the Git boundary compares actual bytes against its committed snapshot.
        write_executable(
            &dir.join("tools/node"),
            r#"#!/usr/bin/env bash
set -euo pipefail
if [[ "$#" == 1 && "$1" == ../../../scripts/check-console-logic.mjs && -f "$1" ]]; then
  printf 'web:logic\n' >> "$FIXTURE_CALLS"
  exit 0
fi
case "${1:-}" in
  scripts/pe-face.mjs) printf 'electron:pe-face\n' >> "$FIXTURE_CALLS"; exit 0 ;;
  scripts/probe-pe-face.mjs) printf 'electron:probe-pe-face\n' >> "$FIXTURE_CALLS"; exit 0 ;;
  -) cat >/dev/null; printf 'electron:asar-check\n' >> "$FIXTURE_CALLS"; exit 0 ;;
  *) exit 93 ;;
esac
"#,
        );
        write_executable(
            &dir.join("tools/npm"),
            r#"#!/usr/bin/env bash
set -euo pipefail
case "$PWD" in
  */device/console-page/web)
    [[ "$#" == 2 && "$1" == run && "$2" == build ]] || exit 94
    printf 'web:build\n' >> "$FIXTURE_CALLS"
    cp src/fixture-page.html dist/index.html ;;
  */device/desktop-electron)
    printf 'electron:npm %s\n' "$*" >> "$FIXTURE_CALLS"
    if [[ "$1" == "run" && "$2" == "dist" ]]; then
      mkdir -p dist/win-unpacked/resources
      printf 'MZ desktop fixture' > dist/win-unpacked/SummriseDesktop.exe
      printf 'asar fixture' > dist/win-unpacked/resources/app.asar
    fi ;;
  *) exit 94 ;;
esac
"#,
        );
        write_executable(
            &dir.join("tools/git"),
            r#"#!/usr/bin/env bash
set -euo pipefail
[[ "$#" == 6 && "$1" == -C && "$2" == "$FIXTURE_ROOT" && "$3" == diff && "$4" == --exit-code && "$5" == -- && "$6" == device/console-page/web/dist/index.html ]] || { echo "git $*" >&2; exit 95; }
printf 'web:diff\n' >> "$FIXTURE_CALLS"
cmp -- "$FIXTURE_ROOT/device/console-page/web/dist/index.html" "$FIXTURE_ROOT/committed-console.html"
"#,
        );
        // Build tools are disposable fixtures; release signing, staging and verification stay real.
        write_executable(
            &dir.join("tools/cargo"),
            r#"#!/usr/bin/env bash
set -euo pipefail
case "$1" in
  run)
    manifest=""; seen_xtask=0; seen_logic=0; seen_payload=0; seen_check=0
    while [[ "$#" -gt 0 ]]; do
      case "$1" in
        --manifest-path) manifest="$2"; shift 2 ;;
        summrise-xtask) seen_xtask=1; shift ;;
        console-logic) seen_logic=1; shift ;;
        payload-contract) seen_payload=1; shift ;;
        --check) seen_check=1; shift ;;
        *) shift ;;
      esac
    done
    if [[ "$manifest" != "$FIXTURE_ROOT/device/Cargo.toml" || $seen_xtask != 1 ]]; then exit 96; fi
    if [[ $seen_logic == 1 && $seen_payload == 1 ]]; then exit 96; fi
    if [[ $seen_payload == 1 ]]; then
      [[ $seen_check == 1 ]] || exit 96
      printf 'web:payload\n' >> "$FIXTURE_CALLS"
    elif [[ $seen_logic == 1 ]]; then
      printf 'web:logic\n' >> "$FIXTURE_CALLS"
    else
      exit 96
    fi
    ;;
  build)
    printf 'cargo:build\n' >> "$FIXTURE_CALLS"
    args="$*"
    if [[ "$args" == *summrise-release* ]]; then
      mkdir -p target/release; cp "$REAL_RELEASE_TOOL" target/release/summrise-release
    fi
    if [[ "$args" == *summrise-device* ]]; then
      mkdir -p target/release; printf 'MZ fixture native Linux hub' > target/release/summrise-device
    fi
    if [[ "$args" == *summrise-broker* ]]; then
      mkdir -p target/release
      printf 'fixture native Linux broker' > target/release/summrise-broker
      printf 'fixture native Linux relay' > target/release/summrise-relay
    fi
    ;;
  xwin)
    printf 'cargo:xwin\n' >> "$FIXTURE_CALLS"
    mkdir -p target/fixture/release
    for name in launch device helper ops ops-bootstrap; do
      printf 'MZ fixture %s exe' "$name" > "target/fixture/release/summrise-$name.exe"
    done
    ;;
  *) exit 92 ;;
esac
"#,
        );
        if nsis {
            write_executable(
                &dir.join("tools/makensis"),
                r#"#!/usr/bin/env bash
set -euo pipefail
printf 'nsis:build\n' >> "$FIXTURE_CALLS"
source=""
for arg; do
  case "$arg" in
    -DVERSION=*) version="${arg#*=}" ;;
    -DCHANNEL=*) channel="${arg#*=}" ;;
    -DSOURCE=*) source="${arg#*=}" ;;
  esac
done
# The publisher assembles the NSIS SOURCE with the four payload exes and NO migration-only
# bootstrap; a missing ops runner would fail the real makensis by name.
for required in summrise-launch.exe summrise-device.exe summrise-helper.exe summrise-ops.exe; do
  [[ -f "$source/$required" ]] || { echo "makensis fixture: missing $required in $source" >&2; exit 1; }
done
[[ ! -e "$source/summrise-ops-bootstrap.exe" ]] || { echo "makensis fixture: bootstrap must not be bundled" >&2; exit 1; }
printf 'nsis:ops-source\n' >> "$FIXTURE_CALLS"
printf 'fixture unsigned setup' > "SummriseSetup-$version-$channel.exe"
"#,
            );
        }
        if authenticode {
            fs::write(
                dir.join("fixture certificate.pfx"),
                b"not a real certificate",
            )
            .unwrap();
            write_executable(&dir.join("tools/signtool"), "#!/usr/bin/env bash\nset -euo pipefail\nprintf '+authenticode-fixture' >> \"${@: -1}\"\n");
        }
        // A host may have fallback NSIS outside PATH. Hide only that external discovery for the
        // no-NSIS fixture, so the actual publisher's absence branch runs on any test host.
        fs::write(
            dir.join("mask external nsis.bash"),
            r#"function [() {
  if builtin [ "$#" -eq 3 ] && builtin [ "$1" = -x ]; then
    case "$2" in /tmp/nsis/*|/c/*|*/tools/nsis/*) return 1 ;; esac
  fi
  builtin [ "$@"
}
"#,
        )
        .unwrap();
        let mirror = Mirror::new(Some(dir.join("mirror")));
        mirror.set(
            "/health",
            Reply::ok(
                br#"{"status":"ok","version":"2.0.987","role":"hub","scope":"hub"}"#.to_vec(),
            ),
        );
        mirror.set(
            "/",
            Reply::ok(
                br#"<html><head><meta name="console-version" content="2.0.987" /></head></html>"#
                    .to_vec(),
            ),
        );
        Self {
            dir,
            mirror,
            public,
            seed,
        }
    }
    fn run(&self, authenticode: bool, origin: &str) -> Output {
        let mut cmd = Command::new("/bin/bash");
        clean(&mut cmd)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.dir.join("tools").display()),
            )
            .env("HOME", self.dir.join("home"))
            .env("NSISDIR", self.dir.join("nsis-data"))
            .env("BASH_ENV", self.dir.join("mask external nsis.bash"))
            .env("REAL_RELEASE_TOOL", tool())
            .env("FIXTURE_ROOT", &self.dir.0)
            .env("FIXTURE_CALLS", self.dir.join("calls"))
            .env("SUMMRISE_LAUNCHER_PUBKEY", &self.public)
            .env("SUMMRISE_RELEASE_PUBKEY", &self.public)
            .env("SUMMRISE_CONSOLE_GRANT_KEY", "ephemeral-test-only-grant")
            .env("SUMMRISE_SOURCE_SHA", "a".repeat(40))
            .env("SUMMRISE_DESKTOP_SOURCE", self.dir.join("desktop-source"))
            .env(
                "SUMMRISE_HELPER_SOURCE",
                self.dir.join("fake-helper/summrise-helper.exe"),
            )
            .arg(self.dir.join("scripts/publish-canary.bash"))
            .args([
                "--version",
                VERSION,
                "--channel",
                "canary",
                "--target",
                "fixture",
            ])
            .arg("--mirror")
            .arg(&self.mirror.url)
            .arg("--launcher-key")
            .arg(&self.seed)
            .arg("--release-key")
            .arg(&self.seed)
            .arg("--out")
            .arg(self.dir.join("out"))
            .arg("--mirror-dir")
            .arg(self.dir.join("mirror"));
        if origin == "hub" {
            cmd.arg("--hub").arg(&self.mirror.url);
        } else {
            cmd.arg("--console").arg(&self.mirror.url);
        }
        if authenticode {
            cmd.env(
                "SUMMRISE_SIGN_PFX",
                self.dir.join("fixture certificate.pfx"),
            );
        }
        cmd.output().unwrap()
    }
    fn expected_names() -> Vec<String> {
        let mut names = Vec::new();
        for role in [
            "launch", "device", "helper", "desktop", "hub", "broker", "relay", "setup",
        ] {
            let base = match role {
                "desktop" => format!("SummriseDesktop-{VERSION}-canary.zip"),
                "setup" => format!("SummriseSetup-{VERSION}-canary.exe"),
                "hub" | "broker" | "relay" => {
                    format!("summrise-{role}-{VERSION}-canary-linux-x86_64")
                }
                _ => format!("summrise-{role}-{VERSION}-canary.exe"),
            };
            names.push(base.clone());
            let sidecar = if base.ends_with("-linux-x86_64") {
                format!("{base}.sidecar.json")
            } else {
                format!("{}.sidecar.json", base.rsplit_once('.').unwrap().0)
            };
            names.push(sidecar);
        }
        names.push(format!("release-{VERSION}-canary.json"));
        names.push(format!("release-{VERSION}-canary.sidecar.json"));
        names.push("inventory.json".to_string());
        names.push("inventory.sidecar.json".to_string());
        names.push("SHA256SUMS".to_string());
        names.push("READY".to_string());
        names.sort();
        names
    }
}

#[test]
fn publisher_rejects_stale_page_before_compiling_or_publishing() {
    let fixture = PublishFixture::new(true, false);
    let source = fixture
        .dir
        .join("device/console-page/web/src/fixture-page.html");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, b"changed console source\n").unwrap();
    let out = fixture.run(false, "console");
    expect_code(&out, 1);
    assert!(
        text(&out).contains("the committed page is stale"),
        "{}",
        text(&out)
    );
    assert!(!text(&out).contains("No such file or directory"));
    assert_eq!(
        fs::read_to_string(fixture.dir.join("calls")).unwrap(),
        "web:logic\nweb:payload\nweb:build\nweb:diff\n"
    );
    assert_eq!(
        fs::read(fixture.dir.join("device/console-page/web/dist/index.html")).unwrap(),
        b"changed console source\n"
    );
    assert!(!fixture.dir.join("device/target").exists());
    assert_eq!(fs::read_dir(fixture.dir.join("out")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(fixture.dir.join("mirror")).unwrap().count(), 0);
    assert!(fixture.mirror.requests.lock().unwrap().is_empty());
}

#[test]
fn publisher_stages_the_complete_22_asset_bundle_and_signs_every_sidecar() {
    let fixture = PublishFixture::new(true, true);
    let out = fixture.run(true, "console");
    expect_code(&out, 0);
    let stdout = text(&out);
    assert!(stdout.contains("staged 22 assets"), "{stdout}");
    assert!(stdout.contains("trusted publisher-signed"), "{stdout}");
    // Build boundaries: the Electron build is replaced by the labelled fixture source; launch,
    // device and ops are xwin-built, hub/broker/relay are native Linux builds, and NSIS builds the
    // setup.
    let calls = fs::read_to_string(fixture.dir.join("calls")).unwrap();
    for expected in ["cargo:build", "cargo:xwin", "nsis:ops-source", "nsis:build"] {
        assert!(
            calls.contains(expected),
            "missing {expected} in calls:\n{calls}"
        );
    }
    assert!(
        !calls.contains("electron:npm"),
        "the prebuilt desktop source must not run the Electron build:\n{calls}"
    );
    let names = PublishFixture::expected_names();
    assert_eq!(names.len(), 22);
    for dir in ["out", "mirror"] {
        let actual: Vec<String> = fs::read_dir(fixture.dir.join(dir))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        let mut sorted = actual.clone();
        sorted.sort();
        assert_eq!(sorted, names, "{dir} must hold the exact 22-asset set");
    }
    let out_dir = fixture.dir.join("out");
    let setup = out_dir.join(format!("SummriseSetup-{VERSION}-canary.exe"));
    let setup_sidecar = out_dir.join(format!("SummriseSetup-{VERSION}-canary.sidecar.json"));
    assert_eq!(
        fs::read(&setup).unwrap(),
        b"fixture unsigned setup+authenticode-fixture"
    );
    expect_code(
        &run_tool(&[
            "verify-artifact",
            "--artifact",
            setup.to_str().unwrap(),
            "--sidecar",
            setup_sidecar.to_str().unwrap(),
            "--public-key",
            &fixture.public,
            "--version",
            VERSION,
            "--channel",
            "canary",
        ]),
        0,
    );
    let device = out_dir.join(format!("summrise-device-{VERSION}-canary.exe"));
    let device_sidecar = out_dir.join(format!("summrise-device-{VERSION}-canary.sidecar.json"));
    expect_code(
        &run_tool(&[
            "verify-artifact",
            "--artifact",
            device.to_str().unwrap(),
            "--sidecar",
            device_sidecar.to_str().unwrap(),
            "--public-key",
            &fixture.public,
            "--version",
            VERSION,
            "--channel",
            "canary",
        ]),
        0,
    );
    // The helper asset is the labelled fixture payload; the Linux hub is the native fixture build.
    assert!(
        fs::read(out_dir.join(format!("summrise-helper-{VERSION}-canary.exe")))
            .unwrap()
            .starts_with(b"MZ rehearsal fake helper payload"),
        "helper is the labelled fixture payload (plus the Authenticode fixture suffix)"
    );
    assert_eq!(
        fs::read(out_dir.join(format!("summrise-hub-{VERSION}-canary-linux-x86_64"))).unwrap(),
        b"MZ fixture native Linux hub"
    );
    assert!(
        fs::metadata(out_dir.join(format!("SummriseDesktop-{VERSION}-canary.zip")))
            .unwrap()
            .len()
            > 0
    );
    // The publisher builds, signs and copies the installer's ops runner into the NSIS SOURCE; the
    // migration-only bootstrap bin is emitted by the same cargo package but never signed/bundled.
    let ops = fs::read(
        fixture
            .dir
            .join("device/target/fixture/release/summrise-ops.exe"),
    )
    .unwrap();
    assert!(
        ops.ends_with(b"+authenticode-fixture"),
        "the publisher signs summrise-ops.exe before makensis copies it into the Setup"
    );
    let bootstrap = fs::read(
        fixture
            .dir
            .join("device/target/fixture/release/summrise-ops-bootstrap.exe"),
    )
    .unwrap();
    assert_eq!(
        bootstrap, b"MZ fixture ops-bootstrap exe",
        "the migration-only bootstrap is not signed or bundled by the publisher"
    );
}

#[test]
fn publisher_without_certificate_reports_unsigned_and_still_stages_22() {
    let fixture = PublishFixture::new(true, false);
    let out = fixture.run(false, "console");
    expect_code(&out, 0);
    assert!(
        text(&out).contains("Authenticode: unsigned"),
        "{}",
        text(&out)
    );
    assert_eq!(fs::read_dir(fixture.dir.join("out")).unwrap().count(), 22);
    assert_eq!(
        fs::read(
            fixture
                .dir
                .join("out")
                .join(format!("SummriseSetup-{VERSION}-canary.exe"))
        )
        .unwrap(),
        b"fixture unsigned setup"
    );
}

#[test]
fn publisher_without_nsis_fails_by_name_and_never_stages_a_partial_bundle() {
    let fixture = PublishFixture::new(false, false);
    let out = fixture.run(false, "console");
    expect_code(&out, 1);
    assert!(
        text(&out).contains("makensis was not found"),
        "{}",
        text(&out)
    );
    assert!(!text(&out).contains("staged 22 assets"));
    assert_eq!(fs::read_dir(fixture.dir.join("out")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(fixture.dir.join("mirror")).unwrap().count(), 0);
}

#[test]
fn publisher_requires_the_served_installer_for_origin_verification() {
    let fixture = PublishFixture::new(true, false);
    fixture.mirror.set(QUALIFIED, Reply::status(404));
    fixture.mirror.set(LEGACY, Reply::status(404));
    let out = fixture.run(false, "console");
    expect_code(&out, 1);
    assert!(text(&out).contains("not served"), "{}", text(&out));
    // The 22-asset bundle was staged before the origin check failed; nothing was published.
    assert_eq!(fs::read_dir(fixture.dir.join("out")).unwrap().count(), 22);
}

#[test]
fn publisher_hub_origin_check_passes_on_the_loopback_fixture() {
    let fixture = PublishFixture::new(true, false);
    let out = fixture.run(false, "hub");
    expect_code(&out, 0);
    let stdout = text(&out);
    assert!(stdout.contains("hub health version"), "{stdout}");
    assert!(stdout.contains("the hub page meta is 2.0.987"), "{stdout}");
    assert!(stdout.contains("verify-release: ok"), "{stdout}");
}

#[test]
fn publisher_refuses_hub_and_console_together() {
    let fixture = PublishFixture::new(false, false);
    let mut cmd = Command::new("/bin/bash");
    clean(&mut cmd)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", fixture.dir.join("tools").display()),
        )
        .env("HOME", fixture.dir.join("home"))
        .env("FIXTURE_ROOT", &fixture.dir.0)
        .env("FIXTURE_CALLS", fixture.dir.join("calls"))
        .env("SUMMRISE_LAUNCHER_PUBKEY", &fixture.public)
        .env("SUMMRISE_RELEASE_PUBKEY", &fixture.public)
        .env("SUMMRISE_CONSOLE_GRANT_KEY", "ephemeral-test-only-grant")
        .arg(fixture.dir.join("scripts/publish-canary.bash"))
        .args(["--version", VERSION, "--channel", "canary"])
        .arg("--mirror")
        .arg(&fixture.mirror.url)
        .arg("--launcher-key")
        .arg(&fixture.seed)
        .arg("--release-key")
        .arg(&fixture.seed)
        .arg("--out")
        .arg(fixture.dir.join("out"))
        .arg("--console")
        .arg(&fixture.mirror.url)
        .arg("--hub")
        .arg(&fixture.mirror.url);
    let out = cmd.output().unwrap();
    expect_code(&out, 2);
    assert!(text(&out).contains("mutually exclusive"), "{}", text(&out));
    assert!(fixture.mirror.requests.lock().unwrap().is_empty());
}
