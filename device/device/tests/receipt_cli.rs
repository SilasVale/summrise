//! Real-binary acceptance for the offline `verify` edge.
//!
//! An outsider has only the exported receipt and the device's public key. These tests run the
//! actual `summrise-receipt` binary (`env!("CARGO_BIN_EXE_summrise-receipt")`) — no mocks, no
//! in-process calls — and pin the two halves of the contract: an honest verdict for a valid
//! signature, and a refusal that never prints the command, its arguments, a digest or an output
//! body when the receipt or the key is wrong.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::process::Output;
use std::sync::atomic::{AtomicU64, Ordering};

use ed25519_dalek::SigningKey;
use summrise_mesh::keys::hex_encode;

const BIN: &str = env!("CARGO_BIN_EXE_summrise-receipt");

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A private `<data>` directory carrying one owner-only Ed25519 seed and one durable run row.
struct Fixture {
    data: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!(
            "summrise-receipt-cli-{}-{}-{n}",
            label,
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("a private temp fixture directory");
        Self { data: path }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(BIN)
            .args(args)
            .output()
            .expect("the receipt binary runs")
    }

    /// Write a 0600 seed and return the device id a caller must pass to `verify`: the lowercase
    /// hex of the Ed25519 public half, never the seed bytes.
    fn write_key(&self) -> String {
        let seed = [0x5au8; 32];
        let device_id = hex_encode(SigningKey::from_bytes(&seed).verifying_key().as_bytes());
        let path = self.data.join("identity.key");
        fs::write(&path, format!("{}\n", hex_encode(&seed))).expect("a fixture seed is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
                .expect("the fixture seed is owner-only");
        }
        device_id
    }

    /// One durable row. The command deliberately carries a credential shape and the preview is
    /// truncated, so a leak of either would be caught by every refusal assertion below.
    fn write_row(&self, id: &str, command: &str, exit_code: Option<i32>, timed_out: bool) {
        let row = serde_json::json!({
            "id": id,
            "command": command,
            "args": ["--flag"],
            "cwd": "/tmp/work",
            "exit_code": exit_code,
            "timed_out": timed_out,
            "duration_ms": 12,
            "started_at_ms": 1_700_000_000_000u64,
            "stdout_bytes": 9_999,
            "stderr_bytes": 0,
            "stdout_preview": "Bearer srm_secret",
            "stderr_preview": "",
        });
        fs::write(self.data.join("runs.jsonl"), format!("{row}\n"))
            .expect("a durable row is written");
    }

    fn issue_to(&self, id: &str, path: &Path) -> Output {
        self.run(&[
            "issue",
            "--data",
            self.data.to_str().expect("a UTF-8 temp path"),
            "--id",
            id,
            "--out",
            path.to_str().expect("a UTF-8 receipt path"),
        ])
    }

    fn verify(&self, receipt: &Path, device: &str, extra: &[&str]) -> Output {
        let mut args = vec![
            "verify",
            "--receipt",
            receipt.to_str().expect("a UTF-8 receipt path"),
            "--device",
            device,
        ];
        args.extend_from_slice(extra);
        self.run(&args)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.data);
    }
}

fn stdout_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn envelope_at(path: &Path) -> serde_json::Value {
    let text = fs::read_to_string(path).expect("the issued receipt is readable");
    serde_json::from_str(&text).expect("the issued receipt is one JSON envelope")
}

/// A refusal must leak neither the signed command (nor its credential shape) nor the preview
/// digest, on either stream. The digest is read from the receipt under test, not hand-guessed.
fn assert_no_leak(output: &Output, digest: &str) {
    for stream in [stdout_text(output), stderr_text(output)] {
        assert!(!stream.contains("Bearer"), "{stream}");
        assert!(!stream.contains("echo "), "{stream}");
        assert!(!stream.contains("srmtok"), "{stream}");
        assert!(!stream.contains("srm_secret"), "{stream}");
        assert!(
            !stream.contains(digest),
            "the preview digest leaked: {stream}"
        );
    }
}

#[test]
fn a_valid_receipt_exits_0_with_an_honest_sentence() {
    let fixture = Fixture::new("valid");
    let device_id = fixture.write_key();
    fixture.write_row("run-ok", "echo Bearer srmtok", Some(0), false);
    let receipt = fixture.data.join("receipt.json");
    let issued = fixture.issue_to("run-ok", &receipt);
    assert!(
        issued.status.success(),
        "issue failed: {}",
        stderr_text(&issued)
    );
    let digest = envelope_at(&receipt)["facts"]["output_sha256"]
        .as_str()
        .expect("the issued envelope carries a preview digest")
        .to_owned();

    let out = fixture.verify(&receipt, &device_id, &[]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "a valid device signature verifies: {}",
        stderr_text(&out)
    );
    let stdout = stdout_text(&out);
    assert!(
        stdout.to_lowercase().contains("signature is valid"),
        "{stdout}"
    );
    assert!(stdout.contains("state: succeeded"), "{stdout}");
    assert!(stdout.contains("signature: valid"), "{stdout}");
    assert!(
        stdout.contains(&format!("device_id: {device_id}")),
        "{stdout}"
    );
    assert!(stdout.contains("run_id: run-ok"), "{stdout}");
    assert!(
        stdout.contains("output_integrity: preview-only"),
        "{stdout}"
    );
    assert!(
        stdout.contains("authorization: not-recorded-v1; see the audit"),
        "{stdout}"
    );
    assert_no_leak(&out, &digest);
}

#[test]
fn a_tampered_receipt_exits_1_and_prints_no_command() {
    let fixture = Fixture::new("tampered");
    let device_id = fixture.write_key();
    fixture.write_row("run-tamper", "echo Bearer srmtok", Some(0), false);
    let receipt = fixture.data.join("receipt.json");
    let issued = fixture.issue_to("run-tamper", &receipt);
    assert!(
        issued.status.success(),
        "issue failed: {}",
        stderr_text(&issued)
    );

    let mut envelope = envelope_at(&receipt);
    let digest = envelope["facts"]["output_sha256"]
        .as_str()
        .expect("a preview digest is recorded")
        .to_owned();
    let command = envelope["facts"]["command"]
        .as_str()
        .expect("the signed command is on the wire")
        .to_owned();
    assert!(command.contains("echo Bearer"), "{command}");

    // Flip exactly one byte of facts.command, keeping both token shapes intact: if the verifier
    // printed the command at all, the "echo "/"Bearer" assertions below would fail.
    let mut bytes = command.into_bytes();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    let tampered = String::from_utf8(bytes).expect("a one-byte flip stays UTF-8");
    assert!(tampered.contains("echo Bearer"), "{tampered}");
    envelope["facts"]["command"] = serde_json::Value::String(tampered);

    let tampered_path = fixture.data.join("tampered.json");
    fs::write(&tampered_path, envelope.to_string()).expect("a tampered receipt is written");
    let out = fixture.verify(&tampered_path, &device_id, &[]);

    assert_eq!(out.status.code(), Some(1), "a tampered receipt is refused");
    assert!(
        out.stdout.is_empty(),
        "no verdict is printed: {}",
        stdout_text(&out)
    );
    assert!(
        stderr_text(&out).contains("Re-export the receipt from the device"),
        "the refusal names the next action: {}",
        stderr_text(&out)
    );
    assert_no_leak(&out, &digest);
}

#[test]
fn a_wrong_key_exits_1() {
    let fixture = Fixture::new("wrong-key");
    let device_id = fixture.write_key();
    fixture.write_row("run-key", "echo Bearer srmtok", Some(0), false);
    let receipt = fixture.data.join("receipt.json");
    let issued = fixture.issue_to("run-key", &receipt);
    assert!(
        issued.status.success(),
        "issue failed: {}",
        stderr_text(&issued)
    );
    let digest = envelope_at(&receipt)["facts"]["output_sha256"]
        .as_str()
        .expect("a preview digest is recorded")
        .to_owned();

    // A different, well-formed 64-hex public key: refusal, never the receipt's verdict.
    let other = SigningKey::from_bytes(&[0x11u8; 32]);
    let wrong_id = hex_encode(other.verifying_key().as_bytes());
    assert_ne!(wrong_id, device_id);

    let out = fixture.verify(&receipt, &wrong_id, &[]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "the other device's key is refused"
    );
    assert!(
        out.stdout.is_empty(),
        "no verdict is printed: {}",
        stdout_text(&out)
    );
    assert!(
        stderr_text(&out).contains("Check the device public key"),
        "the refusal names the next action: {}",
        stderr_text(&out)
    );
    assert_no_leak(&out, &digest);
}

#[test]
fn an_unknown_state_exits_0_with_an_honest_sentence() {
    let fixture = Fixture::new("unknown");
    let device_id = fixture.write_key();
    // No exit status was recorded and the run did not time out: the only honest state is unknown.
    fixture.write_row("run-unknown", "echo Bearer srmtok", None, false);
    let receipt = fixture.data.join("receipt.json");
    let issued = fixture.issue_to("run-unknown", &receipt);
    assert!(
        issued.status.success(),
        "issue failed: {}",
        stderr_text(&issued)
    );
    let digest = envelope_at(&receipt)["facts"]["output_sha256"]
        .as_str()
        .expect("a preview digest is recorded")
        .to_owned();

    let out = fixture.verify(&receipt, &device_id, &[]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "an honest unknown still verifies: {}",
        stderr_text(&out)
    );
    let stdout = stdout_text(&out);
    assert!(stdout.contains("not confirmed"), "{stdout}");
    assert!(
        !stdout.to_lowercase().contains("succeeded"),
        "unknown must never render success: {stdout}"
    );
    assert!(stdout.contains("state: unknown"), "{stdout}");
    assert_no_leak(&out, &digest);
}

#[test]
fn an_oversized_receipt_exits_2_without_a_verdict() {
    let fixture = Fixture::new("oversized");
    let device_id = fixture.write_key();
    fixture.write_row("run-oversize", "echo Bearer srmtok", Some(0), false);
    let receipt = fixture.data.join("receipt.json");
    let issued = fixture.issue_to("run-oversize", &receipt);
    assert!(
        issued.status.success(),
        "issue failed: {}",
        stderr_text(&issued)
    );
    let mut text = fs::read_to_string(&receipt).expect("a valid issued receipt is readable");
    text.push_str(&" ".repeat(1_048_576));
    let oversized = fixture.data.join("oversized.json");
    fs::write(&oversized, text).expect("an over-cap receipt is written");

    let out = fixture.verify(&oversized, &device_id, &[]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "over-cap is a typed I/O refusal: {}",
        stderr_text(&out)
    );
    assert!(out.stdout.is_empty(), "no verdict: {}", stdout_text(&out));
    let err = stderr_text(&out);
    assert!(err.contains("too large"), "{err}");
    assert!(
        !err.contains(oversized.to_str().expect("a UTF-8 path")),
        "no path in the refusal: {err}"
    );
    assert!(!err.contains("srm_secret"), "no command shape: {err}");
}

#[test]
fn a_bare_rust_invocation_exits_2() {
    let fixture = Fixture::new("bare");
    let out = fixture.run(&[]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "bare invocation is a usage refusal: {}",
        stderr_text(&out)
    );
    assert!(
        out.stdout.is_empty(),
        "no verdict on stdout: {}",
        stdout_text(&out)
    );
    assert!(
        stderr_text(&out).contains("usage: summrise-receipt"),
        "usage names the tool: {}",
        stderr_text(&out)
    );
}

#[test]
fn a_rust_help_invocation_exits_2() {
    let fixture = Fixture::new("help");
    for flag in ["--help", "-h", "help"] {
        let out = fixture.run(&[flag]);
        assert_eq!(
            out.status.code(),
            Some(2),
            "{flag} is a usage refusal: {}",
            stderr_text(&out)
        );
        assert!(
            out.stdout.is_empty(),
            "{flag} printed a verdict: {}",
            stdout_text(&out)
        );
        assert!(
            stderr_text(&out).contains("usage: summrise-receipt"),
            "{flag} must pin usage on stderr: {}",
            stderr_text(&out)
        );
    }
}
