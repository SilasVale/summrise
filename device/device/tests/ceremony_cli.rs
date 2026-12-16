//! Real-binary acceptance for the custody ceremony CLI: `--subkey-init`, `--sign-subkey`,
//! `--control-bump-epoch` and the configured root anchor on a placeholder build.
//!
//! The test drives `env!("CARGO_BIN_EXE_summrise-device")` exactly as the operator does on the
//! hub host: one-shot modes before serving, secrets only in owner-only files, exit `0` on
//! success and `2` on a closed refusal whose code is printed once.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;

const BIN: &str = env!("CARGO_BIN_EXE_summrise-device");
const ROOT_SEED: [u8; 32] = [0x31; 32];
const IDENTITY_SEED: [u8; 32] = [0x33; 32];
const OTHER_SEED: [u8; 32] = [0x44; 32];

static NEXT: AtomicU64 = AtomicU64::new(0);

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn public_hex(seed: &[u8; 32]) -> String {
    hex(SigningKey::from_bytes(seed).verifying_key().as_bytes())
}

/// What the binary was compiled with for `SUMMRISE_CONSOLE_GRANT_KEY`, classified the way
/// `build_pin::pinned_console_key` classifies it.
///
/// This is an integration test of a bin-only crate, so it cannot call the crate-private
/// `pinned_console_key()`; mirroring its placeholder/malformed/valid classification keeps the
/// expected CLI refusal honest for every compiled pin, not just CI's valid one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompiledPin {
    /// Absent or the all-zero placeholder: the build pins no console key.
    Placeholder,
    /// Present but not a 32-byte Ed25519 key: the build refuses `root_anchor_malformed`.
    Malformed,
    /// A real compiled key: configuring a different root refuses `root_anchor_mismatch`.
    Valid,
}

fn compiled_pin() -> CompiledPin {
    let Some(text) = option_env!("SUMMRISE_CONSOLE_GRANT_KEY") else {
        return CompiledPin::Placeholder;
    };
    let trimmed = text.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return CompiledPin::Malformed;
    }
    let bytes: Vec<u8> = (0..32)
        .map(|index| u8::from_str_radix(&trimmed[index * 2..index * 2 + 2], 16).expect("hex"))
        .collect();
    if bytes.iter().all(|byte| *byte == 0) {
        return CompiledPin::Placeholder;
    }
    match ed25519_dalek::VerifyingKey::from_bytes(&bytes.try_into().expect("32 bytes")) {
        Ok(_) => CompiledPin::Valid,
        Err(_) => CompiledPin::Malformed,
    }
}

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
            "summrise-ceremony-cli-{}-{}-{n}",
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
    fs::write(path, text).expect("write fixture file");
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("0600 fixture");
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

/// One prepared hub data directory: identity, role.json, offline root key and an epoch-1
/// subkey produced by the real `--subkey-init` / `--sign-subkey` ceremony.
struct Hub {
    _dir: TempDir,
    data: PathBuf,
    root_seed_file: PathBuf,
}

impl Hub {
    fn existing(dir: TempDir, data: PathBuf, root_seed_file: PathBuf) -> Hub {
        Hub {
            _dir: dir,
            data,
            root_seed_file,
        }
    }

    fn role_json(epoch: u64) -> String {
        format!(
            r#"{{"role":"hub","entry":{{"bind":"127.0.0.1:7736","allowed_hosts":["console.saisi.online"],"trusted_proxy":"127.0.0.1"}},"control":{{"store_dir":"control","subkey_key_file":"secrets/epoch-{epoch}.seed","subkey_certificate_file":"secrets/epoch-{epoch}.cert.json","root_public_key_file":"secrets/root.pub","min_epoch":{epoch}}}}}"#
        )
    }

    /// Generate epoch `epoch`'s subkey and certificate with the real CLI, installing them under
    /// `secrets/` and returning the public key.
    fn gen_epoch(&self, epoch: u64) -> String {
        let key_out = self.data.join(format!("secrets/epoch-{epoch}.seed"));
        let pub_out = self.data.join(format!("secrets/epoch-{epoch}.pub"));
        let output = run(&[
            "--subkey-init",
            "--epoch",
            &epoch.to_string(),
            "--key-out",
            key_out.to_str().expect("utf8"),
            "--pub-out",
            pub_out.to_str().expect("utf8"),
        ]);
        assert!(output.status.success(), "subkey-init: {}", stderr(&output));
        let public = fs::read_to_string(&pub_out).expect("the public key file");
        let public = public.trim().to_owned();
        assert_eq!(public.len(), 64, "a 64-hex public key");
        assert!(
            !stdout(&output).contains(&fs::read_to_string(&key_out).expect("seed")),
            "the seed never appears on stdout"
        );
        let cert_out = self.data.join(format!("secrets/epoch-{epoch}.cert.json"));
        let output = run(&[
            "--sign-subkey",
            "--root-key-file",
            self.root_seed_file.to_str().expect("utf8"),
            "--epoch",
            &epoch.to_string(),
            "--subkey-public-key",
            &public,
            "--issued-at-ms",
            &(now_ms().saturating_sub(1_000)).to_string(),
            "--out",
            cert_out.to_str().expect("utf8"),
        ]);
        assert!(output.status.success(), "sign-subkey: {}", stderr(&output));
        public
    }

    fn set_role_epoch(&self, epoch: u64) {
        write_private(&self.data.join("role.json"), &Hub::role_json(epoch));
    }
}

/// Set up a hub data directory with the epoch-1 custody, then designate it through the real
/// one-shot using the configured root anchor (placeholder build: no compile-time pin).
fn designated_hub(label: &str) -> Hub {
    let dir = TempDir::new(label);
    let data = dir.path().join("data");
    fs::create_dir_all(data.join("secrets")).expect("secrets dir");
    write_private(
        &data.join("identity.key"),
        &format!("{}\n", hex(&IDENTITY_SEED)),
    );
    let root_seed_file = dir.path().join("root.seed");
    write_private(&root_seed_file, &format!("{}\n", hex(&ROOT_SEED)));
    fs::write(
        data.join("secrets/root.pub"),
        format!("{}\n", public_hex(&ROOT_SEED)),
    )
    .expect("root pub");
    let hub = Hub::existing(dir, data, root_seed_file);
    hub.set_role_epoch(1);
    hub.gen_epoch(1);
    let output = run(&[
        "--designate-hub",
        "--data",
        hub.data.to_str().expect("utf8"),
    ]);
    assert!(
        output.status.success(),
        "designate with the configured anchor: {}",
        stderr(&output)
    );
    let out = stdout(&output);
    assert!(out.starts_with("hub designated:"), "{out}");
    assert!(out.contains("epoch=1"), "{out}");
    assert!(
        out.contains(&format!("hub={}", public_hex(&IDENTITY_SEED))),
        "{out}"
    );
    assert!(
        out.contains(&format!("workspace={}", workspace_hex(&hub))),
        "{out}"
    );
    hub
}

fn workspace_json(hub: &Hub) -> serde_json::Value {
    serde_json::from_str(
        &fs::read_to_string(hub.data.join("control/workspace.json")).expect("workspace.json"),
    )
    .expect("workspace json")
}

fn workspace_hex(hub: &Hub) -> String {
    workspace_json(hub)["id"]
        .as_str()
        .expect("workspace id")
        .to_owned()
}

#[test]
fn help_lists_the_ceremony_and_custody_flags() {
    let output = run(&["--help"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    for needle in [
        "--subkey-init",
        "--sign-subkey",
        "--control-bump-epoch",
        "--set-workspace-mesh",
        "--broker",
        "--pin",
        "--clear",
        "--epoch",
        "--root-public-key-file",
        "--subkey-certificate-file",
        "--login-link",
    ] {
        assert!(text.contains(needle), "help names {needle}: {text}");
    }
    let lower = text.to_ascii_lowercase();
    for needle in ["subkey", "epoch", "cert"] {
        assert!(lower.contains(needle), "C4 grep hits {needle}");
    }
}

#[test]
fn a_placeholder_build_designates_with_the_configured_anchor_and_refuses_a_mismatched_one() {
    let hub = designated_hub("designate");
    let workspace = workspace_json(&hub);
    assert_eq!(workspace["grant_epoch"], 1);
    assert_eq!(
        workspace["hub"].as_str(),
        Some(public_hex(&IDENTITY_SEED).as_str()),
        "the designation binds workspace.hub to this hub's node id"
    );
    // The wall-clock issuance was fresh, so the opened store's certificate is valid.
    let cert: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(hub.data.join("secrets/epoch-1.cert.json")).expect("cert"),
    )
    .expect("cert json");
    assert_eq!(cert["epoch"], 1);
    assert_eq!(
        cert["public_key"].as_str(),
        Some(hub.gen_public_epoch1().as_str())
    );

    // Another configured anchor disagrees with the build pin only when the build has a real
    // pin; on a placeholder build the file is the anchor and the designation above proved it.
    // A wrong anchor file that is malformed refuses by code once.
    let bad_dir = TempDir::new("designate-bad-anchor");
    let data = bad_dir.path().join("data");
    fs::create_dir_all(data.join("secrets")).expect("secrets");
    write_private(
        &data.join("identity.key"),
        &format!("{}\n", hex(&IDENTITY_SEED)),
    );
    fs::write(data.join("secrets/root.pub"), "not-a-key\n").expect("bad root pub");
    write_private(&data.join("role.json"), &Hub::role_json(1));
    let output = run(&["--designate-hub", "--data", data.to_str().expect("utf8")]);
    assert_eq!(output.status.code(), Some(2), "a bad anchor refuses");
    let err = stderr(&output);
    assert!(
        err.starts_with("summrise-device: root_anchor_malformed: "),
        "{err}"
    );
    assert_eq!(err.matches("root_anchor_malformed").count(), 1, "{err}");
    assert!(
        !data.join("control/workspace.json").exists(),
        "no partial store"
    );
}

impl Hub {
    fn gen_public_epoch1(&self) -> String {
        fs::read_to_string(self.data.join("secrets/epoch-1.pub"))
            .expect("epoch-1 pub")
            .trim()
            .to_owned()
    }
}

#[test]
fn control_bump_epoch_bumps_a_stopped_hub_and_refuses_locked_stale_and_mismatched_calls() {
    let hub = designated_hub("bump");
    let data = hub.data.to_str().expect("utf8");
    let now = now_ms();

    // Epoch 2 custody is generated and installed, and role.json points at it before the bump.
    let public_two = hub.gen_epoch(2);
    hub.set_role_epoch(2);
    let cert: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(hub.data.join("secrets/epoch-2.cert.json")).expect("cert"),
    )
    .expect("cert json");
    assert_eq!(cert["epoch"], 2);
    assert_eq!(cert["public_key"], public_two);

    // A running hub holds control.lock: the bump refuses without touching the workspace.
    let lock_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(hub.data.join("control/control.lock"))
        .expect("lock file");
    lock_file.try_lock().expect("the test holds the hub lock");
    let output = run(&[
        "--control-bump-epoch",
        "--data",
        data,
        "--expect-epoch",
        "1",
    ]);
    assert_eq!(
        output.status.code(),
        Some(2),
        "a running hub refuses the bump"
    );
    let err = stderr(&output);
    assert!(
        err.starts_with("summrise-device: hub_store_locked: "),
        "{err}"
    );
    assert_eq!(err.matches("hub_store_locked").count(), 1, "{err}");
    assert_eq!(workspace_json(&hub)["grant_epoch"], 1);
    drop(lock_file);

    // Wrong expected epoch: refused, nothing written.
    let output = run(&[
        "--control-bump-epoch",
        "--data",
        data,
        "--expect-epoch",
        "9",
    ]);
    assert_eq!(output.status.code(), Some(2));
    let err = stderr(&output);
    assert!(
        err.starts_with("summrise-device: expect_epoch_mismatch: "),
        "{err}"
    );
    assert_eq!(workspace_json(&hub)["grant_epoch"], 1);

    // A foreign root anchor refuses the next epoch's chain check: the configured certificate
    // chains to the real root, not the override. The closed code depends on the build pin the
    // binary compiled with, classified the way `pinned_console_key` reads it: a placeholder build
    // (absent or all-zero key) trusts the configured file and refuses the chain as
    // `subkey_chain_invalid`; a real pin (CI sets the O23 fixture root) refuses the override
    // earlier as `root_anchor_mismatch`; a malformed compiled key refuses as
    // `root_anchor_malformed` before opening the store. All are closed refusals (exit 2) and leave
    // the epoch untouched.
    let other_pub = hub.data.join("secrets/other-root.pub");
    fs::write(&other_pub, format!("{}\n", public_hex(&OTHER_SEED))).expect("other pub");
    let output = run(&[
        "--control-bump-epoch",
        "--data",
        data,
        "--expect-epoch",
        "1",
        "--root-public-key-file",
        other_pub.to_str().expect("utf8"),
    ]);
    assert_eq!(output.status.code(), Some(2));
    let err = stderr(&output);
    let expected = match compiled_pin() {
        CompiledPin::Valid => "summrise-device: root_anchor_mismatch: ",
        CompiledPin::Placeholder => "summrise-device: subkey_chain_invalid: ",
        CompiledPin::Malformed => "summrise-device: root_anchor_malformed: ",
    };
    assert!(err.starts_with(expected), "{err}");
    assert_eq!(workspace_json(&hub)["grant_epoch"], 1);

    // The stopped hub bumps 1 -> 2, printing one line with the new epoch and writing one
    // `workspace.epoch` audit row in the hub's events.jsonl.
    let output = run(&[
        "--control-bump-epoch",
        "--data",
        data,
        "--expect-epoch",
        "1",
    ]);
    assert!(output.status.success(), "bump: {}", stderr(&output));
    let out = stdout(&output);
    assert!(out.starts_with("control bump-epoch: "), "{out}");
    assert!(out.contains("epoch 1 -> 2"), "{out}");
    assert!(
        out.contains(&format!("hub={}", public_hex(&IDENTITY_SEED))),
        "{out}"
    );
    assert!(!out.contains(&hex(&ROOT_SEED)), "the bump prints no seed");
    assert_eq!(workspace_json(&hub)["grant_epoch"], 2);
    let events = fs::read_to_string(hub.data.join("events.jsonl")).expect("events.jsonl");
    let epoch_rows: Vec<_> = events
        .lines()
        .filter(|line| line.contains("\"kind\":\"workspace.epoch\""))
        .collect();
    assert_eq!(epoch_rows.len(), 1, "one epoch audit row: {events}");
    assert!(
        epoch_rows[0].contains("grant_epoch 1 -> 2"),
        "{}",
        epoch_rows[0]
    );

    // Repeating with the old expectation now reports the store is already at 2.
    let output = run(&[
        "--control-bump-epoch",
        "--data",
        data,
        "--expect-epoch",
        "1",
    ]);
    assert_eq!(output.status.code(), Some(2));
    let err = stderr(&output);
    assert!(
        err.starts_with("summrise-device: expect_epoch_mismatch: "),
        "{err}"
    );

    // Bumping 2 -> 3 with the epoch-2 certificate still configured refuses the chain check:
    // the next certificate must name epoch 3.
    let output = run(&[
        "--control-bump-epoch",
        "--data",
        data,
        "--expect-epoch",
        "2",
    ]);
    assert_eq!(output.status.code(), Some(2));
    let err = stderr(&output);
    assert!(
        err.starts_with("summrise-device: subkey_chain_invalid: "),
        "{err}"
    );
    assert_eq!(err.matches("subkey_chain_invalid").count(), 1, "{err}");
    assert_eq!(workspace_json(&hub)["grant_epoch"], 2);

    // An expired epoch-3 certificate refuses too; the generation instant is past the 7-day age.
    hub.gen_epoch_at(3, now.saturating_sub(8 * 24 * 60 * 60 * 1000));
    hub.set_role_epoch(3);
    let output = run(&[
        "--control-bump-epoch",
        "--data",
        data,
        "--expect-epoch",
        "2",
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).starts_with("summrise-device: subkey_chain_invalid: "));
    assert_eq!(workspace_json(&hub)["grant_epoch"], 2);
}

impl Hub {
    fn gen_epoch_at(&self, epoch: u64, issued_at_ms: u64) -> String {
        let key_out = self.data.join(format!("secrets/epoch-{epoch}.seed"));
        let pub_out = self.data.join(format!("secrets/epoch-{epoch}.pub"));
        let output = run(&[
            "--subkey-init",
            "--epoch",
            &epoch.to_string(),
            "--key-out",
            key_out.to_str().expect("utf8"),
            "--pub-out",
            pub_out.to_str().expect("utf8"),
        ]);
        assert!(output.status.success(), "{}", stderr(&output));
        let public = fs::read_to_string(&pub_out).expect("pub").trim().to_owned();
        let cert_out = self.data.join(format!("secrets/epoch-{epoch}.cert.json"));
        let output = run(&[
            "--sign-subkey",
            "--root-key-file",
            self.root_seed_file.to_str().expect("utf8"),
            "--epoch",
            &epoch.to_string(),
            "--subkey-public-key",
            &public,
            "--issued-at-ms",
            &issued_at_ms.to_string(),
            "--out",
            cert_out.to_str().expect("utf8"),
        ]);
        assert!(output.status.success(), "{}", stderr(&output));
        public
    }
}

#[test]
fn ceremony_usage_and_custody_secret_errors_exit_two_and_never_print_secrets() {
    let dir = TempDir::new("errors");
    let key_out = dir.path().join("epoch-1.seed");

    // Initialization with an existing key-out refuses and keeps the file.
    let ok = run(&[
        "--subkey-init",
        "--epoch",
        "1",
        "--key-out",
        key_out.to_str().expect("utf8"),
    ]);
    assert!(ok.status.success(), "{}", stderr(&ok));
    let seed_hex = fs::read_to_string(&key_out)
        .expect("seed")
        .trim()
        .to_owned();
    assert_eq!(seed_hex.len(), 64);
    assert!(!stdout(&ok).contains(&seed_hex), "seed absent from stdout");
    let again = run(&[
        "--subkey-init",
        "--epoch",
        "1",
        "--key-out",
        key_out.to_str().expect("utf8"),
    ]);
    assert_eq!(again.status.code(), Some(2));
    assert!(
        stderr(&again).starts_with("summrise-device: key_exists: "),
        "{}",
        stderr(&again)
    );
    assert_eq!(fs::read_to_string(&key_out).expect("seed").trim(), seed_hex);

    // Epoch 0 is refused before any file is written.
    let zero = dir.path().join("epoch-0.seed");
    let output = run(&[
        "--subkey-init",
        "--epoch",
        "0",
        "--key-out",
        zero.to_str().expect("utf8"),
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(!zero.exists());
    assert!(stderr(&output).contains("--epoch must be at least 1"));

    // Bump on a non-hub role / absent data refuses without a code leakage.
    let node = TempDir::new("node");
    let node_data = node.path().join("data");
    fs::create_dir_all(&node_data).expect("data");
    write_private(&node_data.join("role.json"), r#"{"role":"node"}"#);
    let output = run(&[
        "--control-bump-epoch",
        "--data",
        node_data.to_str().expect("utf8"),
        "--expect-epoch",
        "1",
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("requires the hub role"),
        "{}",
        stderr(&output)
    );
    let output = run(&[
        "--control-bump-epoch",
        "--data",
        "/nonexistent-summrise-dir",
    ]);
    assert_eq!(output.status.code(), Some(2));

    // A stray argument on a ceremony mode is usage, not a silent serve start.
    let output = run(&["--subkey-init", "--epoch", "1", "--bogus"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("unexpected argument '--bogus'"));

    // A loose root seed is refused; a malformed one too; neither prints the seed.
    let loose = dir.path().join("loose.seed");
    fs::write(&loose, format!("{}\n", hex(&ROOT_SEED))).expect("seed");
    fs::set_permissions(&loose, fs::Permissions::from_mode(0o644)).expect("0644");
    let out = dir.path().join("cert.json");
    let output = run(&[
        "--sign-subkey",
        "--root-key-file",
        loose.to_str().expect("utf8"),
        "--epoch",
        "1",
        "--subkey-public-key",
        &public_hex(&IDENTITY_SEED),
        "--out",
        out.to_str().expect("utf8"),
    ]);
    assert_eq!(output.status.code(), Some(2));
    let err = stderr(&output);
    assert!(
        err.starts_with("summrise-device: subkey_seed_permissions: "),
        "{err}"
    );
    assert!(!err.contains(&hex(&ROOT_SEED)), "{err}");
    assert!(!out.exists());
}

#[test]
fn a_sign_subkey_certificate_from_the_holder_chains_to_the_root() {
    let dir = TempDir::new("sign");
    let root_seed = dir.path().join("root.seed");
    write_private(&root_seed, &format!("{}\n", hex(&ROOT_SEED)));
    let subkey_seed = SigningKey::from_bytes(&[0x52; 32]);
    let subkey_hex = hex(subkey_seed.verifying_key().as_bytes());
    let cert_out = dir.path().join("epoch-7.cert.json");
    let output = run(&[
        "--sign-subkey",
        "--root-key-file",
        root_seed.to_str().expect("utf8"),
        "--epoch",
        "7",
        "--subkey-public-key",
        &subkey_hex,
        "--issued-at-ms",
        "1700000000000",
        "--out",
        cert_out.to_str().expect("utf8"),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(
        !text.contains(&hex(&ROOT_SEED)),
        "root seed absent from stdout"
    );
    assert!(!stderr(&output).contains(&hex(&ROOT_SEED)));
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&cert_out).expect("cert")).expect("json");
    let certificate =
        summrise_protocol::SubkeyCertificate::from_value(&value).expect("a certificate document");
    assert_eq!(certificate.epoch, 7);
    assert_eq!(certificate.public_key, subkey_hex);
    certificate
        .verify_chain(
            &SigningKey::from_bytes(&ROOT_SEED).verifying_key(),
            7,
            7,
            1_700_000_001_000,
        )
        .expect("the certificate chains at epoch 7");
    let mode = fs::metadata(&cert_out)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
}

fn mesh_event_rows(hub: &Hub) -> Vec<String> {
    fs::read_to_string(hub.data.join("events.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains("\"kind\":\"workspace.mesh\""))
        .map(str::to_owned)
        .collect()
}

fn valid_pin(seed: u8) -> String {
    // A mesh pin names an Ed25519 public key; derive deterministic valid keys for the tests.
    hex(SigningKey::from_bytes(&[seed; 32])
        .verifying_key()
        .as_bytes())
}

#[test]
fn set_workspace_mesh_sets_two_pins_reloads_clears_and_audits_offline() {
    let hub = designated_hub("mesh-set");
    let data = hub.data.to_str().expect("utf8");
    let broker = "https://100.85.163.159:8443";
    let pin = valid_pin(0x71);
    let next = valid_pin(0x72);

    // One pin: the record is persisted with the canonical broker origin and one audit row.
    let output = run(&[
        "--set-workspace-mesh",
        "--data",
        data,
        "--broker",
        broker,
        "--pin",
        &pin,
    ]);
    assert!(output.status.success(), "set: {}", stderr(&output));
    let out = stdout(&output);
    assert!(out.starts_with("workspace mesh set: "), "{out}");
    assert!(
        out.contains(&format!("workspace={}", workspace_hex(&hub))),
        "{out}"
    );
    assert!(
        out.contains(&format!("hub={}", public_hex(&IDENTITY_SEED))),
        "{out}"
    );
    assert!(out.contains(&format!("broker={broker}")), "{out}");
    assert!(out.contains(&format!("pins={pin}")), "{out}");
    assert!(
        !out.contains(&hex(&ROOT_SEED)),
        "the root seed never prints"
    );
    assert!(
        !out.contains(&hex(&IDENTITY_SEED)),
        "the identity seed never prints"
    );
    let workspace = workspace_json(&hub);
    assert_eq!(workspace["mesh"]["broker"], broker);
    assert_eq!(workspace["mesh"]["pins"], serde_json::json!([pin]));
    assert_eq!(workspace["grant_epoch"], 1, "the mesh write never bumps");
    assert_eq!(
        workspace["hub"],
        serde_json::json!(public_hex(&IDENTITY_SEED)),
        "the hub binding is untouched"
    );
    let events = mesh_event_rows(&hub);
    assert_eq!(events.len(), 1, "one workspace.mesh audit row: {events:?}");
    let row: serde_json::Value = serde_json::from_str(&events[0]).expect("audit row json");
    assert_eq!(
        row["detail"],
        format!(
            "workspace_mesh set; workspace={}; broker={broker}; pins=1",
            workspace_hex(&hub)
        )
    );
    assert_eq!(row["actor"], "session");
    assert!(
        !events[0].contains(&pin),
        "the audit row names the pin count, not the pin"
    );

    // A rotation record carries two pins and replaces the first record; the second row counts 2.
    let output = run(&[
        "--set-workspace-mesh",
        "--data",
        data,
        "--broker",
        broker,
        "--pin",
        &pin,
        "--pin",
        &next,
    ]);
    assert!(output.status.success(), "rotation set: {}", stderr(&output));
    let out = stdout(&output);
    assert!(
        out.contains(&format!("pins={pin},{next}")),
        "pins are printed in trust order: {out}"
    );
    let workspace = workspace_json(&hub);
    assert_eq!(
        workspace["mesh"]["pins"],
        serde_json::json!([pin, next]),
        "the two-pin rotation is stored in trust order"
    );
    let events = mesh_event_rows(&hub);
    assert_eq!(events.len(), 2);
    assert!(
        events[1].contains("pins=2"),
        "the rotation row records the count: {}",
        events[1]
    );

    // Clear removes the record, returns what it removed and writes the clear row; a repeat is
    // idempotent (no write, no third row).
    let output = run(&["--set-workspace-mesh", "--data", data, "--clear"]);
    assert!(output.status.success(), "clear: {}", stderr(&output));
    let out = stdout(&output);
    assert!(out.starts_with("workspace mesh clear: "), "{out}");
    assert!(out.contains("cleared=true"), "{out}");
    assert!(out.contains(&format!("broker={broker}")), "{out}");
    assert!(out.contains(&format!("pins={pin},{next}")), "{out}");
    let workspace = workspace_json(&hub);
    assert!(
        workspace.get("mesh").is_none(),
        "the clear removes the mesh record"
    );
    let events = mesh_event_rows(&hub);
    assert_eq!(events.len(), 3);
    assert!(
        events[2].contains("workspace_mesh cleared;"),
        "the clear row names the removal: {}",
        events[2]
    );
    let output = run(&["--set-workspace-mesh", "--data", data, "--clear"]);
    assert!(
        output.status.success(),
        "idempotent clear: {}",
        stderr(&output)
    );
    let out = stdout(&output);
    assert!(out.contains("cleared=false"), "{out}");
    assert_eq!(
        mesh_event_rows(&hub).len(),
        3,
        "an already-clear workspace writes no new audit row"
    );
    assert!(workspace_json(&hub).get("mesh").is_none());
}

#[test]
fn set_workspace_mesh_needs_no_root_anchor_or_epoch_certificate() {
    let hub = designated_hub("mesh-no-anchor");
    let data = hub.data.to_str().expect("utf8");
    let pin = valid_pin(0x73);
    // The mesh record is admin state, not custody: a stopped hub whose root anchor file is
    // absent and whose epoch certificate is unusable can still be given its mesh record.
    fs::remove_file(hub.data.join("secrets/root.pub")).expect("remove root anchor");
    fs::write(hub.data.join("secrets/epoch-1.cert.json"), b"{}\n").expect("corrupt cert");
    let output = run(&[
        "--set-workspace-mesh",
        "--data",
        data,
        "--broker",
        "https://100.85.163.159:8443",
        "--pin",
        &pin,
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        workspace_json(&hub)["mesh"]["pins"],
        serde_json::json!([pin])
    );
    // The command does not start the hub or bind a listener: control.lock is free again.
    let lock_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(hub.data.join("control/control.lock"))
        .expect("lock file");
    lock_file
        .try_lock()
        .expect("the one-shot released control.lock before exiting");
}

#[test]
fn set_workspace_mesh_refuses_locked_unbound_mismatched_invalid_and_usage_calls() {
    let hub = designated_hub("mesh-refusals");
    let data = hub.data.to_str().expect("utf8");
    let broker = "https://100.85.163.159:8443";
    let pin = valid_pin(0x74);
    let next = valid_pin(0x75);
    let third = valid_pin(0x76);
    let workspace_path = hub.data.join("control/workspace.json");
    let saved = fs::read(&workspace_path).expect("workspace.json");

    // A running hub holds control.lock: the write refuses without touching the workspace.
    let lock_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(hub.data.join("control/control.lock"))
        .expect("lock file");
    lock_file.try_lock().expect("the test holds the hub lock");
    let output = run(&[
        "--set-workspace-mesh",
        "--data",
        data,
        "--broker",
        broker,
        "--pin",
        &pin,
    ]);
    assert_eq!(output.status.code(), Some(2), "a running hub refuses");
    let err = stderr(&output);
    assert!(
        err.starts_with("summrise-device: hub_store_locked: "),
        "{err}"
    );
    assert_eq!(err.matches("hub_store_locked").count(), 1, "{err}");
    assert!(workspace_json(&hub).get("mesh").is_none());
    assert!(mesh_event_rows(&hub).is_empty());
    drop(lock_file);

    // Invalid broker and pin policy: the mesh crate's closed codes, no write and no row.
    let invalid: [(&str, Vec<String>, &str); 5] = [
        ("not-a-url", vec![pin.clone()], "invalid_mesh_broker"),
        (
            "http://100.85.163.159:8443",
            vec![pin.clone()],
            "invalid_mesh_broker",
        ),
        (broker, vec!["zz".to_owned()], "invalid_mesh_pin"),
        (broker, vec![pin.clone(), pin.clone()], "invalid_mesh_pin"),
        (
            broker,
            vec![pin.clone(), next.clone(), third.clone()],
            "too_many_mesh_pins",
        ),
    ];
    for (bad_broker, pins, code) in invalid {
        let mut args = vec![
            "--set-workspace-mesh",
            "--data",
            data,
            "--broker",
            bad_broker,
        ];
        for bad_pin in &pins {
            args.push("--pin");
            args.push(bad_pin.as_str());
        }
        let output = run(&args);
        assert_eq!(output.status.code(), Some(2), "{bad_broker} {pins:?}");
        let err = stderr(&output);
        assert!(
            err.starts_with(&format!("summrise-device: {code}: ")),
            "expected {code}: {err}"
        );
        assert_eq!(err.matches(code).count(), 1, "{err}");
    }
    assert!(workspace_json(&hub).get("mesh").is_none());
    assert!(mesh_event_rows(&hub).is_empty());

    // Usage: missing broker, missing pin, clear combined with broker.
    let output = run(&["--set-workspace-mesh", "--data", data, "--pin", &pin]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("--broker"));
    let output = run(&["--set-workspace-mesh", "--data", data, "--broker", broker]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("--pin"));
    let output = run(&[
        "--set-workspace-mesh",
        "--data",
        data,
        "--clear",
        "--broker",
        broker,
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("--clear cannot be combined"));

    // An unbound store refuses `hub_unbound`; a store bound to another hub refuses
    // `hub_mismatch`; an absent workspace refuses `hub_store_invalid`.
    let mut unbound = workspace_json(&hub);
    unbound.as_object_mut().expect("object").remove("hub");
    fs::write(&workspace_path, serde_json::to_vec(&unbound).expect("json")).expect("write");
    let output = run(&[
        "--set-workspace-mesh",
        "--data",
        data,
        "--broker",
        broker,
        "--pin",
        &pin,
    ]);
    assert_eq!(output.status.code(), Some(2));
    let err = stderr(&output);
    assert!(err.starts_with("summrise-device: hub_unbound: "), "{err}");
    assert_eq!(err.matches("hub_unbound").count(), 1, "{err}");
    fs::write(&workspace_path, &saved).expect("restore workspace");

    let mut foreign = workspace_json(&hub);
    foreign["hub"] = serde_json::json!(public_hex(&OTHER_SEED));
    fs::write(&workspace_path, serde_json::to_vec(&foreign).expect("json")).expect("write");
    let output = run(&[
        "--set-workspace-mesh",
        "--data",
        data,
        "--broker",
        broker,
        "--pin",
        &pin,
    ]);
    assert_eq!(output.status.code(), Some(2));
    let err = stderr(&output);
    assert!(err.starts_with("summrise-device: hub_mismatch: "), "{err}");
    assert_eq!(err.matches("hub_mismatch").count(), 1, "{err}");
    fs::write(&workspace_path, &saved).expect("restore workspace");

    fs::remove_file(&workspace_path).expect("remove workspace");
    let output = run(&[
        "--set-workspace-mesh",
        "--data",
        data,
        "--broker",
        broker,
        "--pin",
        &pin,
    ]);
    assert_eq!(output.status.code(), Some(2));
    let err = stderr(&output);
    assert!(
        err.starts_with("summrise-device: hub_store_invalid: "),
        "{err}"
    );
    fs::write(&workspace_path, &saved).expect("restore workspace");
    assert!(workspace_json(&hub).get("mesh").is_none());
    assert!(mesh_event_rows(&hub).is_empty());

    // A non-hub role is refused as usage before any store access.
    let node_dir = TempDir::new("mesh-node");
    let node_data = node_dir.path().join("data");
    fs::create_dir_all(&node_data).expect("data");
    write_private(&node_data.join("role.json"), r#"{"role":"node"}"#);
    let output = run(&[
        "--set-workspace-mesh",
        "--data",
        node_data.to_str().expect("utf8"),
        "--broker",
        broker,
        "--pin",
        &pin,
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("requires the hub role"),
        "{}",
        stderr(&output)
    );

    // A hub role with no identity.key refuses `hub_identity_unusable` without minting one.
    let no_identity = TempDir::new("mesh-no-identity");
    let no_identity_data = no_identity.path().join("data");
    fs::create_dir_all(no_identity_data.join("secrets")).expect("secrets");
    write_private(&no_identity_data.join("role.json"), &Hub::role_json(1));
    write_private(
        &no_identity_data.join("secrets/root.pub"),
        &format!("{}\n", public_hex(&ROOT_SEED)),
    );
    let output = run(&[
        "--set-workspace-mesh",
        "--data",
        no_identity_data.to_str().expect("utf8"),
        "--broker",
        broker,
        "--pin",
        &pin,
    ]);
    assert_eq!(output.status.code(), Some(2));
    let err = stderr(&output);
    assert!(
        err.starts_with("summrise-device: hub_identity_unusable: "),
        "{err}"
    );
    assert!(!no_identity_data.join("identity.key").exists());
}
