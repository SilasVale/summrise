//! Honesty and privacy gate for the two offline receipt CLIs (Task 7).
//!
//! These tests are black-box: they run the real `summrise-receipt` binary
//! (`env!("CARGO_BIN_EXE_summrise-receipt")`) and assert on both of its streams. They pin the
//! Review Focus lines the happy-path tests do not: an unknown run never produces a signed receipt,
//! the owner-only device key is never written or echoed (and `verify` never reads it), and no
//! refusal echoes a credential, a host path, a command, an arg, a digest or a raw preview byte.
//! Every fixture lives in a private temp directory that is removed on drop; the seed is the fixed
//! TEST value `[0x5a; 32]`, never a real device identity.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use ed25519_dalek::SigningKey;
use sha2::{Digest, Sha256};
use summrise_mesh::keys::hex_encode;

const BIN: &str = env!("CARGO_BIN_EXE_summrise-receipt");
/// A fixed TEST seed. Its public half is the device id; the seed itself must never reach a stream,
/// an issued receipt file or a tool-created file.
const SEED: [u8; 32] = [0x5a; 32];
/// A row preview that carries both a credential shape and a host path. The device scrubs previews
/// when it writes them; even this adversarial shape must never be echoed by the receipt tooling.
const SECRET_PREVIEW: &str = "Bearer srm_secret from /tmp/leak.log";
const SECRET_COMMAND: &str = "echo Bearer srm_secret";
const SECRET_ARG: &str = "--flag";
const SECRET_CWD: &str = "/tmp/work";

static NEXT: AtomicU64 = AtomicU64::new(0);

fn seed_hex() -> String {
    hex_encode(&SEED)
}

fn device_id() -> String {
    hex_encode(SigningKey::from_bytes(&SEED).verifying_key().as_bytes())
}

/// The exact len-prefixed digest the issuer computes over the adversarial preview. Asserting its
/// absence proves a refusal leaks neither the raw preview bytes nor their hash.
fn preview_digest() -> String {
    let input = format!("{}:{}0:", SECRET_PREVIEW.len(), SECRET_PREVIEW);
    hex_encode(&Sha256::digest(input.as_bytes()))
}

/// A private temp data directory; removed on drop so no test writes survive it.
struct Fixture {
    path: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!(
            "summrise-receipt-t7-{}-{}-{n}",
            label,
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("a private temp data directory");
        Self { path }
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.path.join(name);
        fs::write(&path, content).expect("a fixture file is written");
        path
    }

    fn write_key(&self) {
        let path = self.write("identity.key", &format!("{}\n", seed_hex()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
                .expect("the fixture seed is owner-only");
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(BIN)
            .args(args)
            .output()
            .expect("the receipt binary runs")
    }

    fn path_str(&self) -> &str {
        self.path.to_str().expect("a UTF-8 temp path")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// One durable row with a secret-bearing preview, a credential-shaped command/arg and a host path
/// in `cwd`. Every value below is a deliberate leak canary.
fn row(id: &str, command: &str, exit_code: Option<i32>) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "command": command,
        "args": [SECRET_ARG],
        "cwd": SECRET_CWD,
        "exit_code": exit_code,
        "timed_out": false,
        "duration_ms": 12,
        "started_at_ms": 1_700_000_000_000u64,
        "stdout_bytes": 9_999,
        "stderr_bytes": 0,
        "stdout_preview": SECRET_PREVIEW,
        "stderr_preview": "",
    })
}

fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Both streams must be free of the seed, the preview digest and every static canary, plus any
/// caller-supplied extras (such as the temp directory path). This is the privacy gate: success,
/// unknown, `--json`, refusal, usage and I/O paths all pass through the same assertion.
fn assert_clean(output: &Output, extra: &[&str]) {
    let seed = seed_hex();
    let digest = preview_digest();
    let mut needles: Vec<&str> = vec![
        &seed,
        &digest,
        SECRET_PREVIEW,
        SECRET_COMMAND,
        SECRET_ARG,
        SECRET_CWD,
    ];
    needles.extend_from_slice(extra);
    for needle in needles {
        assert!(
            !stdout_text(output).contains(needle),
            "stdout leaked {needle:?}: {}",
            stdout_text(output)
        );
        assert!(
            !stderr_text(output).contains(needle),
            "stderr leaked {needle:?}: {}",
            stderr_text(output)
        );
    }
}

fn json_files(dir: &Fixture) -> Vec<PathBuf> {
    fs::read_dir(&dir.path)
        .expect("the temp dir is readable")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .collect()
}

#[test]
fn a_missing_run_id_is_refused_without_a_receipt() {
    let dir = Fixture::new("missing-run");
    dir.write_key();
    dir.write(
        "runs.jsonl",
        &format!("{}\n", row("run-known", SECRET_COMMAND, Some(0))),
    );

    // A console-only claim ("run-never-started") has no durable row. Issuing must refuse by name
    // with exit 1 and must not create the caller-chosen receipt file — no signed success from a
    // missing device answer.
    let receipt = dir.path.join("never.json");
    let out = dir.run(&[
        "issue",
        "--data",
        dir.path_str(),
        "--id",
        "run-never-started",
        "--out",
        receipt.to_str().expect("a UTF-8 receipt path"),
    ]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "a missing run is a refusal, not a receipt: {}",
        stderr_text(&out)
    );
    assert!(stdout_text(&out).is_empty(), "no envelope on refusal");
    assert!(
        stderr_text(&out).contains("no durable run row has that id"),
        "the refusal names the missing device answer: {}",
        stderr_text(&out)
    );
    assert!(!receipt.exists(), "no receipt file for an unknown run id");
    assert!(
        json_files(&dir).is_empty(),
        "the tool created a .json file for an unknown run"
    );
    assert_clean(&out, &[dir.path_str()]);
}

#[test]
fn the_device_key_is_never_written_or_echoed() {
    let dir = Fixture::new("key");
    dir.write_key();
    dir.write(
        "runs.jsonl",
        &format!(
            "{}\n{}\n",
            row("run-ok", SECRET_COMMAND, Some(0)),
            row("run-unknown", SECRET_COMMAND, None)
        ),
    );

    // Two honest states: exit 0 and an unknown result. Both issue to caller-chosen files.
    let ok = dir.path.join("ok.json");
    let unknown = dir.path.join("unknown.json");
    for (id, path) in [("run-ok", &ok), ("run-unknown", &unknown)] {
        let issued = dir.run(&[
            "issue",
            "--data",
            dir.path_str(),
            "--id",
            id,
            "--out",
            path.to_str().expect("a UTF-8 receipt path"),
        ]);
        assert!(
            issued.status.success(),
            "issue failed: {}",
            stderr_text(&issued)
        );
        assert_clean(&issued, &[dir.path_str()]);
        let wire = fs::read_to_string(path).expect("the issued receipt is readable");
        assert!(!wire.contains(&seed_hex()), "the seed is on the wire");
        assert!(!wire.contains("identity.key"), "a key path is on the wire");
        assert!(
            !wire.contains(SECRET_PREVIEW),
            "raw preview bytes are on the wire"
        );
        // The command IS a signed fact on the wire; that is why the verifier's refusal to print it
        // below is meaningful. Only the raw output preview is reduced to a digest.
        assert!(
            wire.contains(SECRET_COMMAND),
            "the command is a signed fact"
        );
    }

    // The tool mints no key file and no file beyond the two receipts the caller chose.
    let mut names: Vec<String> = fs::read_dir(&dir.path)
        .expect("the temp dir is readable")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["identity.key", "ok.json", "runs.jsonl", "unknown.json"],
        "issue wrote an unexpected file (a key file, perhaps)"
    );

    // `verify` accepts only the public-key hex the caller supplies. Removing the seed file proves
    // it never reads the device key, and the verdict still verifies honestly.
    fs::remove_file(dir.path.join("identity.key")).expect("the fixture key is removable");
    let device = device_id();
    for extra in [Vec::new(), vec!["--json"]] {
        let mut args = vec![
            "verify",
            "--receipt",
            ok.to_str().expect("a UTF-8 receipt path"),
            "--device",
            &device,
        ];
        args.extend_from_slice(&extra);
        let out = dir.run(&args);
        assert_eq!(
            out.status.code(),
            Some(0),
            "verify needs no key file: {}",
            stderr_text(&out)
        );
        let stdout = stdout_text(&out);
        // Text renders `state: succeeded`; --json renders `"state":"succeeded"`.
        assert!(stdout.contains("succeeded"), "{stdout}");
        assert!(stdout.contains("preview-only"), "{stdout}");
        assert_clean(&out, &[dir.path_str()]);
    }

    // An unknown state is still an honest verified receipt: "not confirmed", never "succeeded".
    let unknown_out = dir.run(&[
        "verify",
        "--receipt",
        unknown.to_str().expect("a UTF-8 receipt path"),
        "--device",
        &device,
    ]);
    assert_eq!(unknown_out.status.code(), Some(0));
    let unknown_stdout = stdout_text(&unknown_out);
    assert!(
        unknown_stdout.contains("state: unknown"),
        "{unknown_stdout}"
    );
    assert!(unknown_stdout.contains("not confirmed"), "{unknown_stdout}");
    assert!(
        !unknown_stdout.to_lowercase().contains("succeeded"),
        "unknown rendered as success: {unknown_stdout}"
    );
    assert_clean(&unknown_out, &[dir.path_str()]);

    // I/O and key refusals are fixed sentences: neither the temp path nor a canary is echoed.
    let missing = dir.path.join("absent.json");
    let io = dir.run(&[
        "verify",
        "--receipt",
        missing.to_str().expect("a UTF-8 receipt path"),
        "--device",
        &device,
    ]);
    assert_eq!(io.status.code(), Some(2));
    assert!(
        stderr_text(&io).contains("the receipt file cannot be read"),
        "{}",
        stderr_text(&io)
    );
    assert_clean(&io, &[dir.path_str(), missing.to_str().expect("UTF-8")]);

    let bad_key = dir.run(&[
        "verify",
        "--receipt",
        ok.to_str().expect("a UTF-8 receipt path"),
        "--device",
        "not-a-device-key",
    ]);
    assert_eq!(bad_key.status.code(), Some(1));
    assert!(
        stderr_text(&bad_key).contains("Check the device public key"),
        "{}",
        stderr_text(&bad_key)
    );
    assert_clean(&bad_key, &[dir.path_str()]);
}

#[test]
fn an_error_never_echoes_a_secret_a_path_or_raw_bytes() {
    let dir = Fixture::new("scrub");
    dir.write_key();

    // A newline in the id is refused by core validation AFTER the row (with its secret-bearing
    // preview) has been read and digested. This is a genuine read-then-refuse path, not a case where
    // the secret was never in play.
    let bad_id = "run\nwith-newline";
    dir.write(
        "runs.jsonl",
        &format!("{}\n", row(bad_id, SECRET_COMMAND, Some(0))),
    );
    let receipt = dir.path.join("never.json");
    let refused = dir.run(&[
        "issue",
        "--data",
        dir.path_str(),
        "--id",
        bad_id,
        "--out",
        receipt.to_str().expect("a UTF-8 receipt path"),
    ]);
    assert_eq!(
        refused.status.code(),
        Some(1),
        "invalid facts refuse: {}",
        stderr_text(&refused)
    );
    assert!(!receipt.exists(), "a refused issue creates no receipt");
    assert!(
        stderr_text(&refused).contains("visible ASCII"),
        "the refusal names the rule, not the value: {}",
        stderr_text(&refused)
    );
    assert!(
        stderr_text(&refused).starts_with("refused:"),
        "{}",
        stderr_text(&refused)
    );
    assert_clean(
        &refused,
        &[dir.path_str(), bad_id, SECRET_PREVIEW, SECRET_CWD],
    );

    // A signing-shaped flag is a usage error on the issuer: no console claim can become a receipt.
    let signing = dir.run(&[
        "issue",
        "--sign",
        "--data",
        dir.path_str(),
        "--id",
        "run-any",
    ]);
    assert_eq!(signing.status.code(), Some(2));
    assert!(
        stderr_text(&signing).contains("usage: summrise-receipt issue"),
        "{}",
        stderr_text(&signing)
    );
    assert!(
        json_files(&dir).is_empty(),
        "a usage error created a receipt"
    );
    assert_clean(&signing, &[dir.path_str()]);
}

#[test]
#[cfg(unix)]
fn a_missing_identity_key_is_refused_by_the_cli() {
    let dir = Fixture::new("missing-key");
    dir.write(
        "runs.jsonl",
        &format!("{}\n", row("run-key", SECRET_COMMAND, Some(0))),
    );
    let receipt = dir.path.join("never.json");
    let before: Vec<_> = fs::read_dir(&dir.path)
        .expect("the temp dir is readable")
        .map(|entry| entry.expect("an entry is readable").file_name())
        .collect();

    let out = dir.run(&[
        "issue",
        "--data",
        dir.path_str(),
        "--id",
        "run-key",
        "--out",
        receipt.to_str().expect("a UTF-8 receipt path"),
    ]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "a missing key is a refusal: {}",
        stderr_text(&out)
    );
    assert!(
        stderr_text(&out).contains("identity.key is missing"),
        "the refusal names the missing key: {}",
        stderr_text(&out)
    );
    assert!(stdout_text(&out).is_empty(), "no envelope on refusal");
    assert!(!receipt.exists(), "no receipt was created");
    let after: Vec<_> = fs::read_dir(&dir.path)
        .expect("the temp dir is readable")
        .map(|entry| entry.expect("an entry is readable").file_name())
        .collect();
    assert_eq!(before, after, "no key was minted");
    assert_clean(&out, &[dir.path_str(), &seed_hex()]);
}

#[test]
#[cfg(unix)]
fn a_world_readable_identity_key_is_refused_by_the_cli() {
    use std::os::unix::fs::PermissionsExt;

    let dir = Fixture::new("world-key");
    let key = dir.write("identity.key", &format!("{}\n", seed_hex()));
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644))
        .expect("a world-readable fixture key");
    dir.write(
        "runs.jsonl",
        &format!("{}\n", row("run-key", SECRET_COMMAND, Some(0))),
    );
    let receipt = dir.path.join("never.json");

    let out = dir.run(&[
        "issue",
        "--data",
        dir.path_str(),
        "--id",
        "run-key",
        "--out",
        receipt.to_str().expect("a UTF-8 receipt path"),
    ]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "a 0644 key is a refusal: {}",
        stderr_text(&out)
    );
    assert!(
        stderr_text(&out).contains("identity.key must be mode 0600"),
        "the refusal names the mode rule: {}",
        stderr_text(&out)
    );
    assert!(stdout_text(&out).is_empty(), "no envelope on refusal");
    assert!(!receipt.exists(), "no receipt was created");
    assert!(json_files(&dir).is_empty(), "the refusal created a receipt");
    assert_clean(&out, &[dir.path_str(), &seed_hex()]);
}
