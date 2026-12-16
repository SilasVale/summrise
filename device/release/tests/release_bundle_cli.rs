//! Parity suite for `summrise-stage stage|verify|authority` against the Python oracle
//! `scripts/stage-release-bundle.py` (L23 pack §5). Route A (DECISION-1): `--signer` subprocess
//! is retained, so both implementations call the same real `summrise-release` signer binary
//! (`CARGO_BIN_EXE_summrise-release`). Success parity is mutual recognition (Rust stage ->
//! Python verify and back) plus the normalized-inventory golden in
//! `tests/fixtures/release-bundle/`; failure parity replays the captured goldens byte-for-byte
//! after `<TMP>` placeholder substitution. No `SUMMRISE_RELEASE_TEST_SIGNER` dependency: the
//! harness builds its own paths.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const VERSION: &str = "2.0.987";
const CHANNEL: &str = "canary";
const SOURCE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MIRROR: &str = "https://example.invalid/releases";
const ROLES: [&str; 8] = [
    "launch", "device", "helper", "desktop", "hub", "broker", "relay", "setup",
];
const SOURCE_FILES: [&str; 6] = [
    "src/verify.rs",
    "src/lib.rs",
    "src/document.rs",
    "src/bin/summrise-release/main.rs",
    "src/bin/summrise-release/commands.rs",
    "tests/cli.rs",
];
const DOC: &str = "release-2.0.987-canary.json";
const INVENTORY: &str = "inventory.json";
const INVENTORY_SIG: &str = "inventory.sidecar.json";
const SUMS: &str = "SHA256SUMS";
const READY: &str = "READY";

fn artifact_name(role: &str) -> String {
    match role {
        "desktop" => format!("SummriseDesktop-{VERSION}-{CHANNEL}.zip"),
        "setup" => format!("SummriseSetup-{VERSION}-{CHANNEL}.exe"),
        "hub" | "broker" | "relay" => {
            format!("summrise-{role}-{VERSION}-{CHANNEL}-linux-x86_64")
        }
        _ => format!("summrise-{role}-{VERSION}-{CHANNEL}.exe"),
    }
}

fn sidecar_name(name: &str) -> String {
    // Canonical release convention: `.exe`/`.zip`/`.json` replace; extensionless Linux names
    // append (their dotted version must stay inside the name).
    for extension in [".exe", ".zip", ".json"] {
        if let Some(stem) = name.strip_suffix(extension) {
            return format!("{stem}.sidecar.json");
        }
    }
    format!("{name}.sidecar.json")
}

fn role_key(role: &str) -> &'static str {
    if matches!(role, "hub" | "broker" | "relay") {
        "release"
    } else {
        "launcher"
    }
}

fn bundle_files() -> BTreeSet<String> {
    let mut files = BTreeSet::new();
    for role in ROLES {
        files.insert(artifact_name(role));
        files.insert(sidecar_name(&artifact_name(role)));
    }
    files.insert(DOC.to_string());
    files.insert(sidecar_name(DOC));
    files
}

fn immutable_files() -> BTreeSet<String> {
    let mut files = bundle_files();
    files.insert(INVENTORY.to_string());
    files.insert(INVENTORY_SIG.to_string());
    files
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn record_of(path: &Path) -> Value {
    let mut file = std::fs::File::open(path).unwrap();
    let mut hasher = Sha256::new();
    let mut size: u64 = 0;
    let mut buf = [0u8; 8192];
    loop {
        let n = file.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    json!({"sha256": hex_lower(&hasher.finalize()), "bytes": size})
}

fn sort_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<String, Value> = map
                .iter()
                .map(|(k, v)| (k.clone(), sort_value(v)))
                .collect();
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(sort_value).collect()),
        other => other.clone(),
    }
}

fn canonical_pretty(value: &Value) -> String {
    serde_json::to_string_pretty(&sort_value(value)).unwrap()
}

fn signer_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_summrise-release"))
}

fn stage_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_summrise-stage"))
}

fn python_helper() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/stage-release-bundle.py")
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/release-bundle")
}

struct Fixture {
    root: PathBuf,
    out: PathBuf,
    inputs: BTreeMap<String, PathBuf>,
    seeds: BTreeMap<String, PathBuf>,
    public: BTreeMap<String, String>,
    source_root: PathBuf,
    facts: BTreeMap<String, Value>,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

impl Fixture {
    fn new(name: &str) -> Fixture {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "summrise-release-bundle-{}-{n}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let out = root.join("bundle");
        let mut inputs = BTreeMap::new();
        for role in ROLES {
            let path = root.join(format!("{role} fixture.exe"));
            let mut bytes = b"MZ\x00public test fixture bytes: ".to_vec();
            bytes.extend_from_slice(role.as_bytes());
            std::fs::write(&path, bytes).unwrap();
            inputs.insert(role.to_string(), path);
        }
        let mut seeds = BTreeMap::new();
        let mut public = BTreeMap::new();
        let launcher_seed: Vec<u8> = (0u8..32).collect();
        let mut release_seed: Vec<u8> = (0u8..32).collect();
        release_seed.reverse();
        for (role, data) in [("launcher", launcher_seed), ("release", release_seed)] {
            let seed = root.join(format!("{role}.seed"));
            std::fs::write(&seed, hex_lower(&data)).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&seed, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
            let pubkey = run_ok(
                Command::new(signer_bin())
                    .args(["pubkey", "--key-file"])
                    .arg(&seed),
            );
            seeds.insert(role.to_string(), seed);
            public.insert(role.to_string(), pubkey.trim().to_string());
        }
        let source_root = root.join("release-source");
        std::fs::create_dir_all(source_root.join("tests")).unwrap();
        for name in SOURCE_FILES {
            let path = source_root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("// {name} public test source bytes\n")).unwrap();
        }
        std::fs::write(root.join("Cargo.lock"), "# public test lockfile bytes\n").unwrap();
        std::fs::create_dir_all(root.join("empty-src")).unwrap();
        #[cfg(unix)]
        {
            let target = root.join("bundle-link-target");
            std::fs::create_dir_all(&target).unwrap();
            std::os::unix::fs::symlink(&target, root.join("bundle-link")).unwrap();
        }
        let facts: BTreeMap<String, Value> = [
            ("main".to_string(), json!({"sha": SOURCE})),
            ("tag-receipt".to_string(), json!({"sha": SOURCE})),
            (
                "ci".to_string(),
                json!({
                    "head_sha": SOURCE, "head_branch": "main", "event": "push",
                    "path": ".github/workflows/ci.yml", "status": "completed",
                    "conclusion": "success"
                }),
            ),
            (
                "installer".to_string(),
                json!({
                    "id": 271828, "head_sha": SOURCE,
                    "head_branch": format!("v{VERSION}"), "event": "workflow_dispatch",
                    "path": ".github/workflows/installer.yml", "status": "in_progress",
                    "conclusion": null
                }),
            ),
            (
                "inventory".to_string(),
                json!({"sourceSha": SOURCE, "version": VERSION, "channel": CHANNEL}),
            ),
        ]
        .into_iter()
        .collect();
        Fixture {
            root,
            out,
            inputs,
            seeds,
            public,
            source_root,
            facts,
        }
    }

    fn bundle_base_args(&self, out: &Path) -> Vec<String> {
        vec![
            "--signer".into(),
            signer_bin().to_string_lossy().into_owned(),
            "--out".into(),
            out.to_string_lossy().into_owned(),
            "--version".into(),
            VERSION.into(),
            "--channel".into(),
            CHANNEL.into(),
            "--source-sha".into(),
            SOURCE.into(),
            "--mirror".into(),
            MIRROR.into(),
            "--launcher-pubkey".into(),
            self.public["launcher"].clone(),
            "--release-pubkey".into(),
            self.public["release"].clone(),
            "--release-source-root".into(),
            self.source_root.to_string_lossy().into_owned(),
        ]
    }

    fn stage_args(&self, out: &Path) -> Vec<String> {
        let mut args = self.bundle_base_args(out);
        for role in ROLES {
            args.push(format!("--{role}"));
            args.push(self.inputs[role].to_string_lossy().into_owned());
        }
        args.push("--launcher-seed".into());
        args.push(self.seeds["launcher"].to_string_lossy().into_owned());
        args.push("--release-seed".into());
        args.push(self.seeds["release"].to_string_lossy().into_owned());
        args
    }

    fn append_overrides(args: &mut Vec<String>, overrides: &[(&str, &str)]) {
        for (key, value) in overrides {
            args.push(format!("--{key}"));
            args.push((*value).to_string());
        }
    }

    fn run_rust(&self, mode: &str, args: Vec<String>) -> Output {
        Command::new(stage_bin())
            .arg(mode)
            .args(&args)
            .current_dir(&self.root)
            .output()
            .expect("run summrise-stage")
    }

    fn run_python(&self, mode: &str, args: Vec<String>) -> Output {
        let mut cmd = Command::new("python3");
        cmd.arg(python_helper()).arg(mode).args(&args);
        cmd.current_dir(&self.root)
            .output()
            .expect("run python3 oracle")
    }

    fn rust_stage(&self, out: &Path, overrides: &[(&str, &str)]) -> Output {
        let mut args = self.stage_args(out);
        Self::append_overrides(&mut args, overrides);
        self.run_rust("stage", args)
    }

    fn rust_verify(&self, out: &Path, overrides: &[(&str, &str)]) -> Output {
        let mut args = self.bundle_base_args(out);
        Self::append_overrides(&mut args, overrides);
        self.run_rust("verify", args)
    }

    fn python_stage(&self, out: &Path, overrides: &[(&str, &str)]) -> Output {
        let mut args = self.stage_args(out);
        Self::append_overrides(&mut args, overrides);
        self.run_python("stage", args)
    }

    fn python_verify(&self, out: &Path, overrides: &[(&str, &str)]) -> Output {
        let mut args = self.bundle_base_args(out);
        Self::append_overrides(&mut args, overrides);
        self.run_python("verify", args)
    }

    fn write_facts(&self) -> BTreeMap<String, PathBuf> {
        let dir = self.root.join("facts");
        std::fs::create_dir_all(&dir).unwrap();
        let mut paths = BTreeMap::new();
        for (name, fact) in &self.facts {
            let path = dir.join(format!("{name}.json"));
            std::fs::write(&path, serde_json::to_string(fact).unwrap()).unwrap();
            paths.insert(name.clone(), path);
        }
        paths
    }

    fn authority_args(&self, overrides: &[(&str, &str)]) -> Vec<String> {
        let paths = self.write_facts();
        let mut args = Vec::new();
        for name in ["main", "tag-receipt", "ci", "installer", "inventory"] {
            args.push(format!("--{name}"));
            args.push(paths[name].to_string_lossy().into_owned());
        }
        let base: [(&str, &str); 6] = [
            ("source-sha", SOURCE),
            ("checkout-sha", SOURCE),
            ("version", VERSION),
            ("channel", CHANNEL),
            (
                "tag",
                // leaked once per fixture construction; test-only process.
                Box::leak(format!("v{VERSION}").into_boxed_str()),
            ),
            ("installer-run-id", "271828"),
        ];
        for (key, value) in base {
            args.push(format!("--{key}"));
            args.push(value.to_string());
        }
        Self::append_overrides(&mut args, overrides);
        args
    }

    fn rust_authority(&self, overrides: &[(&str, &str)]) -> Output {
        let args = self.authority_args(overrides);
        self.run_rust("authority", args)
    }

    fn python_authority(&self, overrides: &[(&str, &str)]) -> Output {
        let args = self.authority_args(overrides);
        self.run_python("authority", args)
    }

    fn signer_sidecar(&self, artifact: &Path, out: &Path) {
        run_ok(
            Command::new(signer_bin())
                .args(["sidecar", "--key-file"])
                .arg(&self.seeds["release"])
                .args(["--artifact"])
                .arg(artifact)
                .args(["--version", VERSION, "--channel", CHANNEL, "--out"])
                .arg(out),
        );
    }

    fn refresh_sums(&self) {
        let mut text = String::new();
        for name in immutable_files() {
            let rec = record_of(&self.out.join(&name));
            text.push_str(&format!("{}  {name}\n", rec["sha256"].as_str().unwrap()));
        }
        std::fs::write(self.out.join(SUMS), text).unwrap();
        if self.out.join(READY).exists() {
            let sha = record_of(&self.out.join(SUMS))["sha256"]
                .as_str()
                .unwrap()
                .to_string();
            std::fs::write(self.out.join(READY), format!("{sha}\n")).unwrap();
        }
    }

    fn rewrite_inventory(&self, mutate: impl Fn(&mut Value)) {
        let path = self.out.join(INVENTORY);
        let mut inventory: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        mutate(&mut inventory);
        std::fs::write(&path, format!("{}\n", canonical_pretty(&inventory))).unwrap();
        let sig = self.out.join(INVENTORY_SIG);
        self.signer_sidecar(&path, &sig);
        self.refresh_sums();
    }

    fn resign_inventory(&self) {
        let path = self.out.join(INVENTORY);
        let mut inventory: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let names: Vec<String> = inventory["files"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let mut files = serde_json::Map::new();
        for name in names {
            files.insert(name.clone(), record_of(&self.out.join(&name)));
        }
        inventory["files"] = Value::Object(files);
        std::fs::write(&path, format!("{}\n", canonical_pretty(&inventory))).unwrap();
        let sig = self.out.join(INVENTORY_SIG);
        self.signer_sidecar(&path, &sig);
        self.refresh_sums();
    }

    fn stage_ok(&self) {
        let out = self.rust_stage(&self.out, &[]);
        assert_success(&out, "rust stage");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn run_ok(cmd: &mut Command) -> String {
    let out = cmd.output().expect("spawn command");
    assert!(
        out.status.success(),
        "command failed: {} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn assert_success(out: &Output, label: &str) {
    assert_eq!(
        out.status.code(),
        Some(0),
        "{label}: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn assert_failure(out: &Output, label: &str) -> String {
    assert_eq!(out.status.code(), Some(1), "{label} must exit 1");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        stderr.starts_with("release-bundle: "),
        "{label} stderr must start with prefix: {stderr:?}"
    );
    stderr
}

fn ready_line() -> String {
    format!("READY: complete signed bundle verified for source {SOURCE}\n")
}

// §5-1: complete bundle, self-consistency, cross-verification both ways, normalized golden.
#[test]
fn complete_bundle_rust_stage_then_python_verify_and_golden() {
    let fx = Fixture::new("complete");
    let out = fx.rust_stage(&fx.out, &[]);
    assert_success(&out, "rust stage");
    assert_eq!(String::from_utf8_lossy(&out.stdout), ready_line());
    assert!(out.stderr.is_empty(), "{:?}", out.stderr);

    let inventory_text = std::fs::read_to_string(fx.out.join(INVENTORY)).unwrap();
    let inventory: Value = serde_json::from_str(&inventory_text).unwrap();
    // On-disk bytes are Python-compatible sorted pretty JSON + trailing newline (§3).
    assert_eq!(
        inventory_text,
        format!("{}\n", canonical_pretty(&inventory))
    );
    assert_eq!(inventory["sourceSha"], SOURCE);
    assert_eq!(inventory["version"], VERSION);
    assert_eq!(inventory["channel"], CHANNEL);
    let expected_artifacts: BTreeMap<String, String> = ROLES
        .iter()
        .map(|r| (r.to_string(), artifact_name(r)))
        .collect();
    assert_eq!(
        inventory["artifacts"],
        serde_json::to_value(&expected_artifacts).unwrap()
    );
    assert_eq!(
        inventory["artifacts"].as_object().unwrap().len(),
        8,
        "eight roles"
    );
    assert_eq!(
        inventory["files"].as_object().unwrap().len(),
        18,
        "18 bundle files (8 artifacts + 8 sidecars + document + sidecar)"
    );
    let signer_record = record_of(&signer_bin());
    assert_eq!(inventory["tooling"]["cli"], signer_record);
    let source_keys: BTreeSet<String> = inventory["tooling"]["source"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let expected_source_keys: BTreeSet<String> = SOURCE_FILES
        .iter()
        .map(|s| s.to_string())
        .chain(std::iter::once("Cargo.lock".to_string()))
        .collect();
    assert_eq!(source_keys, expected_source_keys);
    assert_eq!(
        inventory["tooling"]["source"]["Cargo.lock"],
        record_of(&fx.root.join("Cargo.lock"))["sha256"]
    );
    let file_keys: BTreeSet<String> = inventory["files"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(file_keys, bundle_files());
    for name in bundle_files() {
        assert_eq!(
            inventory["files"][&name],
            record_of(&fx.out.join(&name)),
            "files[{name}]"
        );
    }
    let mut on_disk: BTreeSet<String> = std::fs::read_dir(&fx.out)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    let mut expected_disk = immutable_files();
    expected_disk.insert(SUMS.to_string());
    expected_disk.insert(READY.to_string());
    assert_eq!(on_disk.len(), 22, "22 assets in the complete bundle");
    assert_eq!(on_disk, expected_disk);
    on_disk.clear();
    let expected_sums: String = immutable_files()
        .iter()
        .map(|n| {
            format!(
                "{}  {n}\n",
                record_of(&fx.out.join(n))["sha256"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(expected_sums.lines().count(), 20, "20 SHA256SUMS entries");
    assert_eq!(
        std::fs::read_to_string(fx.out.join(SUMS)).unwrap(),
        expected_sums
    );
    assert_eq!(
        std::fs::read_to_string(fx.out.join(READY)).unwrap(),
        format!(
            "{}\n",
            record_of(&fx.out.join(SUMS))["sha256"].as_str().unwrap()
        )
    );
    // Document policy + shapes.
    let doc: Value =
        serde_json::from_str(&std::fs::read_to_string(fx.out.join(DOC)).unwrap()).unwrap();
    assert_eq!(doc["sha256"], record_of(&fx.inputs["device"])["sha256"]);
    assert_eq!(
        doc["artifactUrl"],
        format!("{}/{}", MIRROR, artifact_name("device"))
    );
    assert!(doc["issuedAtMs"].as_u64().is_some_and(|v| v > 0));
    for key in ["artifactSignature", "signature"] {
        let sig = doc[key].as_str().unwrap();
        assert_eq!(sig.len(), 128, "{key}");
        assert!(sig
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    }
    for role in ROLES {
        assert_eq!(
            std::fs::read(fx.out.join(artifact_name(role))).unwrap(),
            std::fs::read(&fx.inputs[role]).unwrap()
        );
    }
    // Two-key map both ways: Windows/desktop artifacts verify with the launcher key only;
    // hub/broker/relay (Linux) verify with the release key only.
    for role in ROLES {
        let artifact = fx.out.join(artifact_name(role));
        let sidecar = fx.out.join(sidecar_name(&artifact_name(role)));
        let other = if role_key(role) == "launcher" {
            "release"
        } else {
            "launcher"
        };
        let wrong = Command::new(signer_bin())
            .args(["verify-artifact", "--artifact"])
            .arg(&artifact)
            .args(["--sidecar"])
            .arg(&sidecar)
            .args(["--version", VERSION, "--channel", CHANNEL, "--public-key"])
            .arg(&fx.public[other])
            .output()
            .unwrap();
        assert_ne!(
            wrong.status.code(),
            Some(0),
            "{other} key must not authenticate {role}"
        );
        let right = Command::new(signer_bin())
            .args(["verify-artifact", "--artifact"])
            .arg(&artifact)
            .args(["--sidecar"])
            .arg(&sidecar)
            .args(["--version", VERSION, "--channel", CHANNEL, "--public-key"])
            .arg(&fx.public[role_key(role)])
            .output()
            .unwrap();
        assert_eq!(
            right.status.code(),
            Some(0),
            "{} key must authenticate {role}: {}",
            role_key(role),
            String::from_utf8_lossy(&right.stderr)
        );
    }

    // Normalized inventory equals the Python-captured golden (§7-3/§4.1-4).
    let mut normalized = inventory.clone();
    normalized["files"].as_object_mut().unwrap().remove(DOC);
    normalized["files"]
        .as_object_mut()
        .unwrap()
        .remove(&sidecar_name(DOC));
    normalized["tooling"].as_object_mut().unwrap().remove("cli");
    let golden =
        std::fs::read_to_string(fixture_dir().join("complete.inventory.normalized.json")).unwrap();
    assert_eq!(format!("{}\n", canonical_pretty(&normalized)), golden);

    // Rust verify, then Python verify (mutual recognition, pack §4.1-3).
    let out = fx.rust_verify(&fx.out, &[]);
    assert_success(&out, "rust verify");
    assert_eq!(String::from_utf8_lossy(&out.stdout), ready_line());
    let out = fx.python_verify(&fx.out, &[]);
    assert_success(&out, "python verify of rust bundle");
    assert_eq!(String::from_utf8_lossy(&out.stdout), ready_line());
}

// §5-1 reverse: Python stage -> Rust verify.
#[test]
fn python_stage_then_rust_verify() {
    let fx = Fixture::new("py-stage");
    let out = fx.python_stage(&fx.out, &[]);
    assert_success(&out, "python stage");
    let out = fx.rust_verify(&fx.out, &[]);
    assert_success(&out, "rust verify of python bundle");
    assert_eq!(String::from_utf8_lossy(&out.stdout), ready_line());
}

// §5-2/3/4/5: stage refusals before READY.
#[test]
fn stage_refusals_before_ready() {
    let fx = Fixture::new("stage-refusals");
    // Missing inputs for every role (including the new helper/desktop/Linux roles).
    for role in ROLES {
        let missing = fx.root.join(format!("missing-{role}.bin"));
        let out = fx.rust_stage(&fx.out, &[(role, missing.to_string_lossy().as_ref())]);
        let stderr = assert_failure(&out, "missing input");
        assert!(
            stderr.contains(&format!("not a regular file: missing-{role}.bin")),
            "{stderr}"
        );
        assert!(!fx.out.join(READY).exists());
    }
    // Wrong seed/public-key pair: no output directory is created.
    let out = fx.rust_stage(
        &fx.out,
        &[("release-pubkey", fx.public["launcher"].as_str())],
    );
    let stderr = assert_failure(&out, "wrong seed pair");
    assert!(stderr.contains("seed/public key mismatch"), "{stderr}");
    assert!(!fx.out.exists());
    // Existing destination is never overwritten.
    std::fs::create_dir_all(&fx.out).unwrap();
    let sentinel = fx.out.join("keep.txt");
    std::fs::write(&sentinel, b"owned bytes").unwrap();
    let out = fx.rust_stage(&fx.out, &[]);
    let stderr = assert_failure(&out, "existing destination");
    assert!(
        stderr.contains("output collision; refusing overwrite"),
        "{stderr}"
    );
    assert_eq!(std::fs::read(&sentinel).unwrap(), b"owned bytes");
    assert_eq!(
        std::fs::read_dir(&fx.out).unwrap().count(),
        1,
        "sentinel only"
    );
    std::fs::remove_dir_all(&fx.out).unwrap();
    // Same input for two roles.
    let device = fx.inputs["device"].to_string_lossy().into_owned();
    let out = fx.rust_stage(&fx.out, &[("setup", &device)]);
    let stderr = assert_failure(&out, "input collision");
    assert!(stderr.contains("artifact input collision"), "{stderr}");
    assert!(!fx.out.join(READY).exists());
    // Input inside the destination. Python `stage()` checks the output
    // collision before the inside-destination check, and a file inside the
    // destination makes it non-empty, so the collision refusal is the
    // oracle-visible outcome here (the inside check is shadowed by it).
    std::fs::create_dir_all(&fx.out).unwrap();
    let inside = fx.out.join("inside.exe");
    std::fs::write(&inside, b"inside bytes").unwrap();
    let inside_text = inside.to_string_lossy().into_owned();
    let out = fx.rust_stage(&fx.out, &[("setup", &inside_text)]);
    let stderr = assert_failure(&out, "input inside destination");
    assert!(
        stderr.contains("output collision; refusing overwrite"),
        "{stderr}"
    );
}

// §5-6/7: tampered bytes invalidate READY; wrong expectations refuse.
#[test]
fn tampered_and_wrong_expectations_refuse() {
    let fx = Fixture::new("tamper");
    fx.stage_ok();
    let setup = fx.out.join(artifact_name("setup"));
    std::fs::write(&setup, b"MZchanged bytes").unwrap();
    let out = fx.rust_verify(&fx.out, &[]);
    assert_failure(&out, "tampered setup");
    assert!(!fx.out.join(READY).exists(), "READY invalidated");
    assert_eq!(
        std::fs::read(&setup).unwrap(),
        b"MZchanged bytes",
        "failed bytes preserved"
    );

    let fx2 = Fixture::new("wrong-expect");
    let cases: Vec<Vec<(&str, &str)>> = vec![
        vec![("source-sha", "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")],
        vec![("version", "2.0.988")],
        vec![("channel", "stable")],
        vec![("release-pubkey", fx2.public["launcher"].as_str())],
        vec![("launcher-pubkey", fx2.public["release"].as_str())],
    ];
    for (i, changes) in cases.iter().enumerate() {
        let target = fx2.root.join(format!("bundle-{i}"));
        let out = fx2.rust_stage(&target, &[]);
        assert_success(&out, "stage for wrong-expectation case");
        let out = fx2.rust_verify(&target, changes);
        assert_failure(&out, "wrong expectation");
        assert!(!target.join(READY).exists());
    }
}

// §5-8/9: signature corruptions fail even when outer signatures are honestly re-made.
#[test]
fn bad_signatures_fail_even_when_resigned() {
    for role in ["setup", "helper", "desktop", "hub", "broker", "relay"] {
        let fx = Fixture::new(&format!("bad-artifact-sig-{role}"));
        fx.stage_ok();
        let sidecar_path = fx.out.join(sidecar_name(&artifact_name(role)));
        let mut data: Value =
            serde_json::from_str(&std::fs::read_to_string(&sidecar_path).unwrap()).unwrap();
        data["signature"] = Value::String("00".repeat(64));
        std::fs::write(&sidecar_path, serde_json::to_string(&data).unwrap()).unwrap();
        fx.resign_inventory();
        let out = fx.rust_verify(&fx.out, &[]);
        let stderr = assert_failure(&out, &format!("bad {role} artifact signature"));
        assert!(stderr.contains("verify-artifact"), "{role}: {stderr}");
        assert!(!fx.out.join(READY).exists(), "{role}");
    }

    for field in ["signature", "artifactSignature"] {
        let fx = Fixture::new(&format!("bad-inner-{field}"));
        fx.stage_ok();
        let doc_path = fx.out.join(DOC);
        let mut document: Value =
            serde_json::from_str(&std::fs::read_to_string(&doc_path).unwrap()).unwrap();
        document[field] = Value::String("00".repeat(64));
        std::fs::write(
            &doc_path,
            format!("{}\n", serde_json::to_string(&document).unwrap()),
        )
        .unwrap();
        let doc_sidecar = fx.out.join(sidecar_name(DOC));
        fx.signer_sidecar(&doc_path, &doc_sidecar);
        fx.resign_inventory();
        assert!(fx.out.join(READY).is_file());
        let out = fx.rust_verify(&fx.out, &[]);
        let stderr = assert_failure(&out, "bad inner signature");
        assert!(stderr.contains("verify-document"), "{stderr}");
        assert!(!fx.out.join(READY).exists());
        let after: Value =
            serde_json::from_str(&std::fs::read_to_string(&doc_path).unwrap()).unwrap();
        assert_eq!(after[field], "00".repeat(64));
    }
}

// §5-10/13: source-pin and CLI-pin comparisons (tooling before any signer call).
#[test]
fn tooling_pin_comparisons() {
    // Missing source pin.
    let fx = Fixture::new("pin-missing");
    fx.stage_ok();
    std::fs::remove_file(fx.source_root.join("src/verify.rs")).unwrap();
    let out = fx.rust_verify(&fx.out, &[]);
    let stderr = assert_failure(&out, "missing source pin");
    assert!(stderr.contains("release source pin is missing"), "{stderr}");
    assert!(!fx.out.join(READY).exists());

    // Changed source pin.
    let fx = Fixture::new("pin-changed");
    fx.stage_ok();
    std::fs::write(
        fx.source_root.join("src/lib.rs"),
        "// changed public test source bytes\n",
    )
    .unwrap();
    let out = fx.rust_verify(&fx.out, &[]);
    let stderr = assert_failure(&out, "changed source pin");
    assert!(stderr.contains("recorded tooling pins differ"), "{stderr}");

    // Recorded CLI must be the CLI that verifies (stand-in bytes differ).
    let fx = Fixture::new("pin-cli");
    fx.stage_ok();
    let other = fx.root.join("other-summrise-release");
    let mut bytes = std::fs::read(signer_bin()).unwrap();
    bytes.push(0);
    std::fs::write(&other, &bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let other_text = other.to_string_lossy().into_owned();
    let out = fx.rust_verify(&fx.out, &[("signer", &other_text)]);
    let stderr = assert_failure(&out, "other CLI");
    assert!(stderr.contains("recorded tooling pins differ"), "{stderr}");
    assert!(!fx.out.join(READY).exists());

    // Rewritten recorded CLI hash (honestly re-signed inventory) still refuses.
    let fx = Fixture::new("pin-rewritten");
    fx.stage_ok();
    fx.rewrite_inventory(|inv| {
        inv["tooling"]["cli"]["sha256"] = Value::String("00".repeat(32));
    });
    let out = fx.rust_verify(&fx.out, &[]);
    let stderr = assert_failure(&out, "rewritten CLI hash");
    assert!(stderr.contains("recorded tooling pins differ"), "{stderr}");
}

// §5-12 (DECISION-1 retained semantics): legacy signer without verify-document is refused.
#[test]
fn legacy_signer_without_verify_document_is_refused() {
    let fx = Fixture::new("legacy-standin");
    fx.stage_ok();
    // Stand-in whose bytes differ from the recorded CLI: refused by the tooling
    // comparison before the first signer call (Python default legacy stand-in).
    let standin = fx.root.join("stand-in-summrise-release");
    let mut bytes = std::fs::read(signer_bin()).unwrap();
    bytes.push(0);
    std::fs::write(&standin, &bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&standin, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let standin_text = standin.to_string_lossy().into_owned();
    let out = fx.rust_verify(&fx.out, &[("signer", &standin_text)]);
    let stderr = assert_failure(&out, "legacy stand-in");
    assert!(stderr.contains("recorded tooling pins differ"), "{stderr}");
    assert!(!fx.out.join(READY).exists());
}

#[cfg(unix)]
#[test]
fn legacy_wrapper_signer_missing_verify_document_is_refused() {
    // Stronger legacy shape: the wrapper's own bytes are recorded at stage time, so the
    // tooling comparison passes and the refusal comes from the verify-document call.
    let fx = Fixture::new("legacy-wrapper");
    let wrapper = fx.root.join("legacy-summrise-release");
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = \"verify-document\" ]; then echo legacy-signer-has-no-verify-document >&2; exit 9; fi\nexec '{}' \"$@\"\n",
        signer_bin().display()
    );
    std::fs::write(&wrapper, script).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let wrapper_text = wrapper.to_string_lossy().into_owned();
    // Python `stage()` ends with a self-verify (`write_new(READY, verify(a))`),
    // which calls the signer's `verify-document`; a legacy signer without it
    // therefore refuses the stage itself, before READY is written.
    let out = fx.rust_stage(&fx.out, &[("signer", &wrapper_text)]);
    let stderr = assert_failure(&out, "stage via legacy wrapper");
    assert!(
        stderr.contains("verify-document failed (exit 9)"),
        "{stderr}"
    );
    assert!(!fx.out.join(READY).exists());
    let out = fx.rust_verify(&fx.out, &[("signer", &wrapper_text)]);
    let stderr = assert_failure(&out, "legacy wrapper verify");
    assert!(
        stderr.contains("verify-document failed (exit 9)"),
        "{stderr}"
    );
    assert!(!fx.out.join(READY).exists());
}

// §5-13: unsigned change, checksum tamper, omitted member, extra/symlink members.
#[test]
fn inventory_and_checksum_tampering_refused() {
    // Unsigned inventory source change.
    let fx = Fixture::new("unsigned-inv");
    fx.stage_ok();
    let path = fx.out.join(INVENTORY);
    let mut data: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    data["sourceSha"] = Value::String("b".repeat(40));
    std::fs::write(&path, serde_json::to_string(&data).unwrap()).unwrap();
    fx.refresh_sums();
    let out = fx.rust_verify(&fx.out, &[("source-sha", &"b".repeat(40))]);
    let stderr = assert_failure(&out, "unsigned inventory change");
    assert!(stderr.contains("verify-artifact"), "{stderr}");

    // Checksum file tamper.
    let fx = Fixture::new("sums-tamper");
    fx.stage_ok();
    std::fs::write(fx.out.join(SUMS), "forged checksum list\n").unwrap();
    let out = fx.rust_verify(&fx.out, &[]);
    let stderr = assert_failure(&out, "checksum tamper");
    assert!(stderr.contains("checksum closure differs"), "{stderr}");

    // Omitted role even with signed inventory (setup, helper, desktop and the Linux roles).
    for role in ["setup", "helper", "desktop", "hub", "broker", "relay"] {
        let fx = Fixture::new(&format!("omitted-{role}"));
        fx.stage_ok();
        fx.rewrite_inventory(|inv| {
            inv["artifacts"].as_object_mut().unwrap().remove(role);
        });
        // rewrite_inventory re-signs the inventory but files[] still lists the omitted artifact;
        // that is exactly the Python sub-case shape (artifacts pop, resign_inventory).
        let out = fx.rust_verify(&fx.out, &[]);
        let stderr = assert_failure(&out, &format!("omitted {role}"));
        assert!(
            stderr.contains("inventory is incomplete"),
            "{role}: {stderr}"
        );
    }

    // Extra output file.
    let fx = Fixture::new("extra-output");
    fx.stage_ok();
    let extra = fx.out.join("unexpected.exe");
    std::fs::write(&extra, b"not an inventory member").unwrap();
    let out = fx.rust_verify(&fx.out, &[]);
    let stderr = assert_failure(&out, "extra output");
    assert!(stderr.contains("bundle file set differs"), "{stderr}");
    assert!(!fx.out.join(READY).exists());
    std::fs::remove_file(&extra).unwrap();
    #[cfg(unix)]
    for role in ["setup", "desktop", "hub", "helper", "broker", "relay"] {
        let fx = Fixture::new(&format!("symlink-{role}"));
        fx.stage_ok();
        let target = fx.out.join(artifact_name(role));
        std::fs::remove_file(&target).unwrap();
        std::os::unix::fs::symlink(&fx.inputs[role], &target).unwrap();
        let out = fx.rust_verify(&fx.out, &[]);
        let stderr = assert_failure(&out, &format!("symlink member {role}"));
        assert!(
            stderr.contains(&format!("not a regular file: {}", artifact_name(role))),
            "{role}: {stderr}"
        );
    }
}

// §5-14: metadata table + the min-version leading-zero asymmetry (§1 of the pack).
#[test]
fn invalid_metadata_refused_before_signing_and_min_version_asymmetry() {
    let fx = Fixture::new("metadata");
    let cases: Vec<(Vec<(&str, &str)>, &str)> = vec![
        (vec![("version", "02.0.987")], "invalid version"),
        (vec![("version", "../2.0.987")], "invalid version"),
        (vec![("min-version", "0.1")], "invalid minimum version"),
        (vec![("channel", "nightly")], "invalid channel"),
        (
            vec![("source-sha", "short")],
            "source SHA must be exact lowercase 40-hex commit",
        ),
        (
            vec![("source-sha", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")],
            "source SHA must be exact lowercase 40-hex commit",
        ),
        (vec![("launcher-pubkey", "FFFF")], "invalid public key"),
        (
            vec![("mirror", "http://example.invalid")],
            "mirror must be an HTTPS base",
        ),
        (
            vec![("mirror", "https://user:password@example.invalid")],
            "mirror must be an HTTPS base",
        ),
        (
            vec![("mirror", "https://example.invalid/releases?x=1")],
            "mirror must be an HTTPS base",
        ),
        (
            vec![("mirror", "https://example.invalid/releases#frag")],
            "mirror must be an HTTPS base",
        ),
        (
            vec![("mirror", "https://example.invalid/releases/")],
            "mirror must be an HTTPS base",
        ),
        (
            vec![("mirror", "https://example.invalid/releases ")],
            "mirror must be an HTTPS base",
        ),
    ];
    for (changes, needle) in cases {
        let out = fx.rust_stage(&fx.out, &changes);
        let stderr = assert_failure(&out, "invalid metadata");
        assert!(stderr.contains(needle), "{stderr} lacks {needle}");
        assert!(!fx.out.exists(), "nothing staged for {changes:?}");
    }
    // Asymmetry pin: min-version may carry leading zeros; version may not (checked above).
    let out = fx.rust_stage(&fx.out, &[("min-version", "00.01.0")]);
    assert_success(&out, "min-version leading zeros accepted");
    let out = fx.rust_verify(&fx.out, &[("min-version", "00.01.0")]);
    assert_success(&out, "verify with leading-zero min-version");
    // Python reader accepts the Rust bundle with that asymmetry intact.
    let out = fx.python_verify(&fx.out, &[("min-version", "00.01.0")]);
    assert_success(&out, "python verify leading-zero min-version");
}

// §5-11/15: named CLI pin contract.
#[test]
fn named_signing_cli_pin_contract() {
    let fx = Fixture::new("named-pin");
    fx.stage_ok();
    let inventory: Value =
        serde_json::from_str(&std::fs::read_to_string(fx.out.join(INVENTORY)).unwrap()).unwrap();
    let recorded_sha = inventory["tooling"]["cli"]["sha256"]
        .as_str()
        .unwrap()
        .to_string();
    let recorded_bytes = inventory["tooling"]["cli"]["bytes"].to_string();

    // Half pins are refused by name on reader and writer alike.
    for changes in [
        vec![("expected-cli-sha256", recorded_sha.as_str())],
        vec![("expected-cli-bytes", recorded_bytes.as_str())],
    ] {
        let out = fx.rust_verify(&fx.out, &changes);
        let stderr = assert_failure(&out, "half pin verify");
        assert!(
            stderr.contains("the signing CLI pin must be given as a pair"),
            "{stderr}"
        );
        assert!(!fx.out.join(READY).exists());
        // Re-stage READY for the next subcase by verifying cleanly.
        let out = fx.rust_verify(&fx.out, &[]);
        assert_success(&out, "re-verify restores READY");
    }
    // Writer refuses a named pin even when complete.
    let fresh_out = fx.root.join("bundle-writer-pin");
    let out = fx.rust_stage(
        &fresh_out,
        &[
            ("expected-cli-sha256", recorded_sha.as_str()),
            ("expected-cli-bytes", recorded_bytes.as_str()),
        ],
    );
    let stderr = assert_failure(&out, "writer named pin");
    assert!(stderr.contains("belongs to the reader"), "{stderr}");

    // Bad formats on the reader.
    let out = fx.rust_verify(
        &fx.out,
        &[
            (
                "expected-cli-sha256",
                "ABABABABABABABABABABABABABABABABABABABABABABABABABABABABABABAB",
            ),
            ("expected-cli-bytes", "1"),
        ],
    );
    let stderr = assert_failure(&out, "bad named sha format");
    assert!(
        stderr.contains("the named signing CLI sha256 is not a lowercase 64-hex digest"),
        "{stderr}"
    );
    for bad_bytes in [
        "0",
        "-1",
        "abc",
        "999999999999999999999999999999999999999999",
    ] {
        // The last value is a positive integer (Python int is unbounded): with the correct
        // sha it must fail the tooling comparison, not the format check.
        let out = fx.rust_verify(
            &fx.out,
            &[
                ("expected-cli-sha256", recorded_sha.as_str()),
                ("expected-cli-bytes", bad_bytes),
            ],
        );
        let stderr = assert_failure(&out, "bad named bytes");
        if bad_bytes == "999999999999999999999999999999999999999999" {
            assert!(stderr.contains("recorded tooling pins differ"), "{stderr}");
        } else {
            assert!(
                stderr.contains("the named signing CLI byte length is not a positive integer"),
                "{stderr} for {bad_bytes}"
            );
        }
        let out = fx.rust_verify(&fx.out, &[]);
        assert_success(&out, "restore READY");
    }

    // Reader is a different binary (bytes +1) but names the recorded pair: accepted.
    let reader = fx.root.join("reader-summrise-release");
    let mut bytes = std::fs::read(signer_bin()).unwrap();
    bytes.push(0);
    std::fs::write(&reader, &bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&reader, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let reader_text = reader.to_string_lossy().into_owned();
    let out = fx.rust_verify(
        &fx.out,
        &[
            ("signer", &reader_text),
            ("expected-cli-sha256", recorded_sha.as_str()),
            ("expected-cli-bytes", recorded_bytes.as_str()),
        ],
    );
    assert_success(&out, "named pin accepts different reader binary");
    // Wrong byte length / wrong sha under the named pin: refused.
    for changes in [
        vec![
            ("signer", reader_text.as_str()),
            ("expected-cli-sha256", recorded_sha.as_str()),
            ("expected-cli-bytes", "1"),
        ],
        vec![
            ("signer", reader_text.as_str()),
            (
                "expected-cli-sha256",
                "0000000000000000000000000000000000000000000000000000000000000000",
            ),
            ("expected-cli-bytes", recorded_bytes.as_str()),
        ],
    ] {
        let out = fx.rust_verify(&fx.out, &changes);
        let stderr = assert_failure(&out, "named pin mismatch");
        assert!(stderr.contains("recorded tooling pins differ"), "{stderr}");
    }
    // Omitting the named pin keeps the stricter comparison.
    let out = fx.rust_verify(&fx.out, &[("signer", &reader_text)]);
    let stderr = assert_failure(&out, "unnamed different reader");
    assert!(stderr.contains("recorded tooling pins differ"), "{stderr}");

    // Named pin never relaxes the source comparison.
    let fx = Fixture::new("named-pin-source");
    fx.stage_ok();
    let inventory: Value =
        serde_json::from_str(&std::fs::read_to_string(fx.out.join(INVENTORY)).unwrap()).unwrap();
    let recorded_sha = inventory["tooling"]["cli"]["sha256"]
        .as_str()
        .unwrap()
        .to_string();
    let recorded_bytes = inventory["tooling"]["cli"]["bytes"].to_string();
    std::fs::write(
        fx.source_root.join("src/document.rs"),
        "// changed public test source bytes\n",
    )
    .unwrap();
    let out = fx.rust_verify(
        &fx.out,
        &[
            ("expected-cli-sha256", recorded_sha.as_str()),
            ("expected-cli-bytes", recorded_bytes.as_str()),
        ],
    );
    let stderr = assert_failure(&out, "named pin does not relax source pins");
    assert!(stderr.contains("recorded tooling pins differ"), "{stderr}");
}

// §5-16..22: authority group.
#[test]
fn authority_agreement_table() {
    let mut fx = Fixture::new("authority");
    let out = fx.rust_authority(&[]);
    assert_success(&out, "authority success");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("AUTHORITY: checkout/main/tag/CI/installer/inventory agree for {SOURCE}\n")
    );
    assert!(!fx.root.join(READY).exists());
    // Python accepts the same receipt set.
    let out = fx.python_authority(&[]);
    assert_success(&out, "python authority success");
    // Installer id in string form is accepted too (pack §3).
    fx.facts.get_mut("installer").unwrap()["id"] = Value::String("271828".into());
    let out = fx.rust_authority(&[]);
    assert_success(&out, "authority installer string id");
    fx.facts.get_mut("installer").unwrap()["id"] = json!(271828);

    // Each changed source authority refuses.
    for (fact, field) in [
        ("main", "sha"),
        ("tag-receipt", "sha"),
        ("ci", "head_sha"),
        ("installer", "head_sha"),
        ("inventory", "sourceSha"),
    ] {
        fx.facts.get_mut(fact).unwrap()[field] = Value::String("b".repeat(40));
        let out = fx.rust_authority(&[]);
        let stderr = assert_failure(&out, "changed authority");
        assert!(stderr.contains("authority source SHA differs"), "{stderr}");
        fx.facts.get_mut(fact).unwrap()[field] = Value::String(SOURCE.into());
    }
    let out = fx.rust_authority(&[("checkout-sha", &"b".repeat(40))]);
    let stderr = assert_failure(&out, "checkout mismatch");
    assert!(
        stderr.contains("authority checkout/source SHA differs"),
        "{stderr}"
    );

    // CI must be the successful push on main for the exact workflow.
    for field in ["head_branch", "event", "path", "status", "conclusion"] {
        let before = fx.facts["ci"][field].clone();
        fx.facts.get_mut("ci").unwrap()[field] = Value::String("wrong".into());
        let out = fx.rust_authority(&[]);
        let stderr = assert_failure(&out, "CI field");
        assert!(
            stderr.contains("authority exact main CI is not successful"),
            "{stderr}"
        );
        fx.facts.get_mut("ci").unwrap()[field] = before;
    }

    // Installer identity/tag substitution.
    for (field, wrong) in [
        ("id", json!(271829)),
        ("path", json!("other.yml")),
        ("event", json!("pull_request")),
        ("head_branch", json!("main")),
    ] {
        let before = fx.facts["installer"][field].clone();
        fx.facts.get_mut("installer").unwrap()[field] = wrong;
        let out = fx.rust_authority(&[]);
        let stderr = assert_failure(&out, "installer substitution");
        assert!(
            stderr.contains("authority installer identity differs"),
            "{stderr}"
        );
        fx.facts.get_mut("installer").unwrap()[field] = before;
    }
    let out = fx.rust_authority(&[("tag", "v2.0.988")]);
    let stderr = assert_failure(&out, "tag substitution");
    assert!(
        stderr.contains("authority tag/version/channel differs"),
        "{stderr}"
    );

    // Inventory version/channel are authority inputs.
    for (field, wrong) in [("version", "2.0.988"), ("channel", "stable")] {
        let before = fx.facts["inventory"][field].clone();
        fx.facts.get_mut("inventory").unwrap()[field] = Value::String(wrong.into());
        let out = fx.rust_authority(&[]);
        let stderr = assert_failure(&out, "inventory field");
        assert!(
            stderr.contains("authority tag/version/channel differs"),
            "{stderr}"
        );
        fx.facts.get_mut("inventory").unwrap()[field] = before;
    }

    // Installer run states.
    for (status, conclusion) in [
        ("completed", json!("failure")),
        ("completed", json!("cancelled")),
    ] {
        fx.facts.get_mut("installer").unwrap()["status"] = Value::String(status.into());
        fx.facts.get_mut("installer").unwrap()["conclusion"] = conclusion;
        let out = fx.rust_authority(&[]);
        let stderr = assert_failure(&out, "installer run state");
        assert!(
            stderr.contains("authority installer run failed or is not running"),
            "{stderr}"
        );
    }
    fx.facts.get_mut("installer").unwrap()["status"] = Value::String("completed".into());
    fx.facts.get_mut("installer").unwrap()["conclusion"] = json!("success");
    let out = fx.rust_authority(&[]);
    assert_success(&out, "installer completed/success");
    fx.facts.get_mut("installer").unwrap()["status"] = Value::String("in_progress".into());
    fx.facts.get_mut("installer").unwrap()["conclusion"] = Value::Null;

    // Non-object receipt and invalid JSON are business failures, never panics.
    fx.facts.insert("main".into(), json!([1, 2, 3]));
    let out = fx.rust_authority(&[]);
    let stderr = assert_failure(&out, "non-object receipt");
    assert!(
        stderr.contains("authority receipt is not an object"),
        "{stderr}"
    );
    fx.facts.insert("main".into(), json!({"sha": SOURCE}));
    let bad = fx.root.join("facts/main.json");
    std::fs::write(&bad, "{not json").unwrap();
    // write_facts inside authority_args rewrites valid JSON, so corrupt via a fresh arg run:
    let mut args = fx.authority_args(&[]);
    // Replace the --main value with the corrupted file written after write_facts.
    std::fs::write(&bad, "{not json").unwrap();
    for i in 0..args.len() {
        if args[i] == "--main" {
            args[i + 1] = bad.to_string_lossy().into_owned();
        }
    }
    let out = fx.run_rust("authority", args);
    let stderr = assert_failure(&out, "invalid JSON receipt");
    assert!(!stderr.is_empty());
}

#[test]
fn authority_draft_receipts_stable() {
    let fx = Fixture::new("authority-draft");
    let bundle = fx.root.join("downloaded");
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::write(bundle.join("artifact.exe"), b"MZx").unwrap();
    let before = json!({
        "isDraft": true, "tagName": format!("v{VERSION}"),
        "assets": [{"id": 42, "name": "artifact.exe", "size": 3}]
    });
    let before_path = fx.root.join("before.json");
    let after_path = fx.root.join("after.json");
    std::fs::write(&before_path, serde_json::to_string(&before).unwrap()).unwrap();
    std::fs::write(&after_path, serde_json::to_string(&before).unwrap()).unwrap();
    let owned: Vec<(String, String)> = vec![
        (
            "release-before".to_string(),
            before_path.to_string_lossy().into_owned(),
        ),
        (
            "release-after".to_string(),
            after_path.to_string_lossy().into_owned(),
        ),
        ("bundle".to_string(), bundle.to_string_lossy().into_owned()),
    ];
    let refs: Vec<(&str, &str)> = owned
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let out = fx.rust_authority(&refs);
    assert_success(&out, "draft receipts agree");

    for (field, wrong) in [
        ("id", json!(43)),
        ("name", json!("other.exe")),
        ("size", json!(4)),
    ] {
        let mut after = before.clone();
        after["assets"][0][field] = wrong;
        std::fs::write(&after_path, serde_json::to_string(&after).unwrap()).unwrap();
        let out = fx.rust_authority(&refs);
        let stderr = assert_failure(&out, "draft asset changed");
        assert!(
            stderr.contains("authority draft file set or sizes differ")
                || stderr.contains("authority draft asset identities changed"),
            "{stderr}"
        );
    }
    for (field, wrong) in [("isDraft", json!(false)), ("tagName", json!("v2.0.988"))] {
        let mut after = before.clone();
        after[field] = wrong;
        std::fs::write(&after_path, serde_json::to_string(&after).unwrap()).unwrap();
        let out = fx.rust_authority(&refs);
        let stderr = assert_failure(&out, "draft identity changed");
        assert!(
            stderr.contains("authority release is not the expected draft"),
            "{stderr}"
        );
    }
    let mut after = before.clone();
    after["assets"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": 43, "name": "extra.exe", "size": 3}));
    std::fs::write(&after_path, serde_json::to_string(&after).unwrap()).unwrap();
    let out = fx.rust_authority(&refs);
    let stderr = assert_failure(&out, "draft extra asset");
    assert!(
        stderr.contains("authority draft file set or sizes differ"),
        "{stderr}"
    );
    // Only two of the trio: incomplete.
    std::fs::write(&after_path, serde_json::to_string(&before).unwrap()).unwrap();
    let out = fx.rust_authority(&refs[..2]);
    let stderr = assert_failure(&out, "partial draft trio");
    assert!(
        stderr.contains("authority asset receipt arguments are incomplete"),
        "{stderr}"
    );
}

// Golden replay (§7): Python-captured argv/stdout/stderr/exit, placeholders substituted.
#[test]
fn golden_corpus_matches_python_capture() {
    let dir = fixture_dir();
    let mut names: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.to_string_lossy().ends_with(".args.json") {
            names.push(path.file_stem().unwrap().to_str().unwrap().to_string());
            // file_stem of "<name>.args.json" is "<name>.args"; strip that suffix below.
        }
    }
    let mut cases: Vec<String> = names
        .into_iter()
        .map(|n| n.strip_suffix(".args").unwrap_or(&n).to_string())
        .collect();
    cases.sort();
    assert!(cases.len() >= 20, "corpus unexpectedly small: {cases:?}");

    for name in &cases {
        if !cfg!(unix) && name == "stage_output_symlink" {
            continue;
        }
        let fx = Fixture::new(&format!("golden-{name}"));
        let args_text = std::fs::read_to_string(dir.join(format!("{name}.args.json"))).unwrap();
        let template: Vec<String> = serde_json::from_str(&args_text).unwrap();
        let substitutions: Vec<(String, String)> = vec![
            (
                "<SIGNER>".into(),
                signer_bin().to_string_lossy().into_owned(),
            ),
            ("<TMP>".into(), fx.root.to_string_lossy().into_owned()),
            ("<OUT>".into(), fx.out.to_string_lossy().into_owned()),
            (
                "<OUTLINK>".into(),
                fx.root.join("bundle-link").to_string_lossy().into_owned(),
            ),
            (
                "<SRCROOT>".into(),
                fx.source_root.to_string_lossy().into_owned(),
            ),
            (
                "<EMPTY_SRCROOT>".into(),
                fx.root.join("empty-src").to_string_lossy().into_owned(),
            ),
            (
                "<MISSING_SIGNER>".into(),
                fx.root
                    .join("no-such-signer")
                    .to_string_lossy()
                    .into_owned(),
            ),
            (
                "<SEED_launcher>".into(),
                fx.seeds["launcher"].to_string_lossy().into_owned(),
            ),
            (
                "<SEED_release>".into(),
                fx.seeds["release"].to_string_lossy().into_owned(),
            ),
            ("<PUBKEY_launcher>".into(), fx.public["launcher"].clone()),
            ("<PUBKEY_release>".into(), fx.public["release"].clone()),
        ];
        let mut subs: Vec<(String, String)> = substitutions;
        for role in ROLES {
            subs.push((
                format!("<INPUT_{role}>"),
                fx.inputs[role].to_string_lossy().into_owned(),
            ));
        }
        let fact_paths = fx.write_facts();
        for (fact, path) in &fact_paths {
            subs.push((
                format!("<FACT_{fact}>"),
                path.to_string_lossy().into_owned(),
            ));
        }
        let substitute = |text: &str| -> String {
            let mut out = text.to_string();
            for (token, value) in &subs {
                out = out.replace(token.as_str(), value);
            }
            out
        };
        let argv: Vec<String> = template.iter().map(|a| substitute(a)).collect();
        let out = Command::new(stage_bin())
            .args(&argv)
            .current_dir(&fx.root)
            .output()
            .expect("run summrise-stage golden");
        let want_stdout = std::fs::read(dir.join(format!("{name}.stdout.txt"))).unwrap();
        let want_stderr = std::fs::read(dir.join(format!("{name}.stderr.txt"))).unwrap();
        let want_exit: i32 = std::fs::read_to_string(dir.join(format!("{name}.exit")))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(out.stdout, want_stdout, "{name} stdout");
        assert_eq!(out.stderr, want_stderr, "{name} stderr");
        assert_eq!(out.status.code(), Some(want_exit), "{name} exit");
    }
}

// CLI surface (slice-1 precedent): help 0, usage 2, full names only, = and space forms.
#[test]
fn cli_surface_help_and_usage() {
    for mode in ["stage", "verify", "authority"] {
        for flag in ["--help", "-h"] {
            let out = Command::new(stage_bin())
                .args([mode, flag])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(0), "{mode} {flag}");
            assert!(
                String::from_utf8_lossy(&out.stdout).contains("usage: summrise-stage"),
                "{mode} {flag} stdout lacks usage"
            );
            assert!(out.stderr.is_empty(), "{mode} {flag} stderr not empty");
        }
    }
    let usage_cases: Vec<Vec<String>> = vec![
        vec![],
        vec!["bogus-subcommand".into()],
        vec!["stage".into()],
        vec!["verify".into(), "--vers".into(), VERSION.into()],
        vec!["stage".into(), "--bogus".into(), "x".into()],
        vec!["authority".into(), "--source-sha".into()],
        vec!["verify".into(), "positional".into()],
    ];
    for args in usage_cases {
        let out = Command::new(stage_bin()).args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?} stdout not empty");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("usage: summrise-stage"),
            "{args:?} stderr lacks usage"
        );
    }
    // `--opt=value` form works end to end.
    let fx = Fixture::new("cli-equals");
    let paths = fx.write_facts();
    let mut args: Vec<String> = vec!["authority".into()];
    for name in ["main", "tag-receipt", "ci", "installer", "inventory"] {
        args.push(format!("--{name}={}", paths[name].display()));
    }
    args.push(format!("--source-sha={SOURCE}"));
    args.push(format!("--checkout-sha={SOURCE}"));
    args.push(format!("--version={VERSION}"));
    args.push(format!("--channel={CHANNEL}"));
    args.push(format!("--tag=v{VERSION}"));
    args.push("--installer-run-id=271828".into());
    let out = Command::new(stage_bin()).args(&args).output().unwrap();
    assert_success(&out, "authority --opt=value form");
    // `--` terminates options: a following token is an unexpected positional -> 2.
    let out = Command::new(stage_bin())
        .args(["verify", "--", "--help"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    // A writer helper used elsewhere in this file must stay referenced.
    let _ = std::io::sink().write_all(b"");
}
