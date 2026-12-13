//! The I/O edge of verifiable receipts: issue a device-signed envelope, and verify one offline.
//!
//! Everything that can be decided without I/O lives in `summrise_core::receipt`. This binary does
//! only what the core deliberately cannot: read the device's owner-only seed, read the bounded
//! append-only history, hash the scrubbed preview, and read a caller-chosen receipt file. It never
//! mints an identity, never invents a fact, and never prints a command, digest or output body.

use std::env;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use ed25519_dalek::{SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use summrise_core::receipt::{
    canonical_message, sign, verify as core_verify, OutputIntegrity, OutputScope, ReceiptEnvelope,
    ReceiptError, ReceiptFacts, ReceiptState, ReceiptVerdict,
};

mod issue;

pub(crate) use issue::*;
use summrise_mesh::keys::{hex_decode, hex_encode};

/// The device's existing mesh identity: the same file `identity.rs` loads, in the same hex format.
const IDENTITY_FILE: &str = "identity.key";
/// The durable history files, in the order the device's own `get` searches them (newest first).
const HISTORY_FILE: &str = "runs.jsonl";
const ROTATED_HISTORY_FILE: &str = "runs.1.jsonl";
/// The device's own cap: only the newest 8 MiB of a history file is ever read.
const HISTORY_READ_BYTES: u64 = 8 * 1024 * 1024;
/// A caller-chosen receipt is hostile input: read at most 1 MiB, plus one sentinel byte so an
/// exactly-at-cap file is accepted and one byte over is refused. Mirrored by Node's
/// RECEIPT_READ_BYTES in `scripts/verify-receipt.mjs`.
pub(crate) const RECEIPT_READ_BYTES: u64 = 1_048_576;
const SEED_BYTES: usize = 32;
/// `--help` lists both subcommands: an outsider must discover the offline verifier from the binary.
const USAGE: &str = "usage: summrise-receipt <subcommand> [options]\n  issue  --data <dir> --id <run> [--out <path>]\n  verify --receipt <path> --device <64 lowercase hex> [--json]";
const ISSUE_USAGE: &str = "usage: summrise-receipt issue --data <dir> --id <run> [--out <path>]";
const VERIFY_USAGE: &str =
    "usage: summrise-receipt verify --receipt <path> --device <64 lowercase hex> [--json]";
/// The only two next-action sentences a `verify` refusal may print. They name an action, never a
/// path, a hex value, a command, a digest or an output body.
const VERIFY_REISSUE: &str = "Re-export the receipt from the device.";
const VERIFY_CHECK_KEY: &str = "Check the device public key.";
/// Fixed I/O sentences: no path, raw byte, command or digest is ever interpolated. The read
/// sentence keeps the wording already pinned by `receipt_honesty.rs`; the over-cap sentence is
/// the same next action the Node verifier prints for its `receipt-too-large` refusal.
const VERIFY_READ_IO: &str = "the receipt file cannot be read";
const VERIFY_TOO_LARGE: &str = "The receipt file is too large; re-export a single v1 receipt.";

/// A `verify` refusal. Every rendered message is a fixed string: a receipt or key problem names
/// the next action, and neither a path nor a byte from the receipt can reach the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VerifyError {
    /// The envelope is malformed, unsupported, or no longer bears a valid signature.
    Receipt,
    /// The caller's public key is malformed or does not match the receipt's device.
    Key,
    /// The command line was not usable.
    Usage(&'static str),
    /// The caller-chosen receipt file could not be read.
    Io(&'static str),
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Receipt => f.write_str(VERIFY_REISSUE),
            Self::Key => f.write_str(VERIFY_CHECK_KEY),
            Self::Usage(reason) => f.write_str(reason),
            Self::Io(reason) => write!(f, "I/O error: {reason}"),
        }
    }
}

struct VerifyArgs {
    receipt: PathBuf,
    device: String,
    json: bool,
}

fn parse_verify_args(argv: &[String]) -> Result<VerifyArgs, VerifyError> {
    if argv.first().map(String::as_str) != Some("verify") {
        return Err(VerifyError::Usage(VERIFY_USAGE));
    }
    let mut receipt = None;
    let mut device = None;
    let mut json = false;
    let mut index = 1;
    while index < argv.len() {
        match argv[index].as_str() {
            "--json" if !json => {
                json = true;
                index += 1;
            }
            "--receipt" if receipt.is_none() => {
                let value = argv
                    .get(index + 1)
                    .ok_or(VerifyError::Usage(VERIFY_USAGE))?;
                receipt = Some(PathBuf::from(value));
                index += 2;
            }
            "--device" if device.is_none() => {
                let value = argv
                    .get(index + 1)
                    .ok_or(VerifyError::Usage(VERIFY_USAGE))?;
                device = Some(value.clone());
                index += 2;
            }
            _ => return Err(VerifyError::Usage(VERIFY_USAGE)),
        }
    }
    Ok(VerifyArgs {
        receipt: receipt.ok_or(VerifyError::Usage(VERIFY_USAGE))?,
        device: device.ok_or(VerifyError::Usage(VERIFY_USAGE))?,
        json,
    })
}

/// The verifying key is the device id the caller supplies: 64 lowercase hex characters of the
/// Ed25519 **public** half. No key file is read, no download and no trust-on-first-use; a bad or
/// off-curve key is a key refusal, never an invented identity.
fn decode_device_key(text: &str) -> Result<VerifyingKey, VerifyError> {
    if text.len() != 64
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(VerifyError::Key);
    }
    let bytes = hex_decode(text).map_err(|_| VerifyError::Key)?;
    let public: [u8; 32] = bytes.try_into().map_err(|_| VerifyError::Key)?;
    VerifyingKey::from_bytes(&public).map_err(|_| VerifyError::Key)
}

/// Read a caller-chosen receipt with a hard 1 MiB cap. One extra byte is read as a sentinel:
/// exactly at the cap is accepted, one byte over is a typed refusal, and an over-cap file is never
/// truncated or parsed. Open, read, UTF-8 decode and over-cap failures never embed the path or a
/// raw byte in the error — every reason is a `&'static str`.
fn read_capped(path: &Path) -> Result<String, VerifyError> {
    let file = File::open(path).map_err(|_| VerifyError::Io(VERIFY_READ_IO))?;
    let mut bytes = Vec::new();
    file.take(RECEIPT_READ_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| VerifyError::Io(VERIFY_READ_IO))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > RECEIPT_READ_BYTES {
        return Err(VerifyError::Io(VERIFY_TOO_LARGE));
    }
    String::from_utf8(bytes).map_err(|_| VerifyError::Io(VERIFY_READ_IO))
}

/// Parse, then verify. An unknown field in the envelope or its facts is a refusal before any
/// value is trusted. The device id chooses the honest next action: a mismatch means the caller
/// presented the wrong key; a matching id with a failing signature means the receipt changed.
fn verify_receipt(args: &VerifyArgs) -> Result<(ReceiptVerdict, ReceiptEnvelope), VerifyError> {
    let text = read_capped(&args.receipt)?;
    let envelope: ReceiptEnvelope =
        serde_json::from_str(&text).map_err(|_| VerifyError::Receipt)?;
    let key = decode_device_key(&args.device)?;
    let verdict = core_verify(&envelope, &key).map_err(|_| {
        if envelope.facts.device_id == args.device {
            VerifyError::Receipt
        } else {
            VerifyError::Key
        }
    })?;
    Ok((verdict, envelope))
}

fn state_name(state: ReceiptState) -> &'static str {
    match state {
        ReceiptState::Succeeded => "succeeded",
        ReceiptState::Failed => "failed",
        ReceiptState::TimedOut => "timed_out",
        ReceiptState::Unknown => "unknown",
    }
}

fn integrity_name(integrity: OutputIntegrity) -> &'static str {
    match integrity {
        OutputIntegrity::PreviewOnly => "preview-only",
        OutputIntegrity::None => "none",
    }
}

/// The complete success field set: the verdict sentence plus the six named fields. Neither the
/// command, the args, the preview digest nor any output body is interpolated here. `device_id`
/// and `run_id` are core-validated visible-ASCII ids; `signature` is the boolean verdict word,
/// never the raw signature bytes.
fn render_text(verdict: &ReceiptVerdict, envelope: &ReceiptEnvelope) -> String {
    format!(
        "{}\nstate: {}\nsignature: valid\ndevice_id: {}\nrun_id: {}\noutput_integrity: {}\nauthorization: not-recorded-v1; see the audit",
        verdict.sentence(),
        state_name(verdict.state),
        envelope.facts.device_id,
        envelope.facts.run_id,
        integrity_name(verdict.output_integrity),
    )
}

/// The same fields as one JSON object, with the sentence under `verdict`.
fn render_json(verdict: &ReceiptVerdict, envelope: &ReceiptEnvelope) -> String {
    serde_json::json!({
        "verdict": verdict.sentence(),
        "state": state_name(verdict.state),
        "signature": "valid",
        "device_id": envelope.facts.device_id,
        "run_id": envelope.facts.run_id,
        "output_integrity": integrity_name(verdict.output_integrity),
        "authorization": "not-recorded-v1; see the audit",
    })
    .to_string()
}

/// Refusals (missing run, unusable key, invalid facts) exit 1; usage and I/O errors exit 2.
fn exit_code(error: &IssueError) -> i32 {
    match error {
        IssueError::Usage(_) | IssueError::Io(_) => 2,
        _ => 1,
    }
}

fn verify_exit_code(error: &VerifyError) -> i32 {
    match error {
        VerifyError::Usage(_) | VerifyError::Io(_) => 2,
        VerifyError::Receipt | VerifyError::Key => 1,
    }
}

fn main() {
    let argv: Vec<String> = env::args().skip(1).collect();
    // Bare invocation and every help spelling are usage refusals in BOTH CLIs: exit 2, usage on
    // stderr, no verdict on stdout. Only the language-specific usage text differs.
    if argv.is_empty() || matches!(argv[0].as_str(), "--help" | "-h" | "help") {
        eprintln!("{USAGE}");
        std::process::exit(verify_exit_code(&VerifyError::Usage(USAGE)));
    }
    match argv[0].as_str() {
        "issue" => {
            let args = match parse_args(&argv) {
                Ok(args) => args,
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(2);
                }
            };
            let line = match issue_json(&args.data, &args.id) {
                Ok(line) => line,
                Err(error) => {
                    let code = exit_code(&error);
                    eprintln!("{error}");
                    std::process::exit(code);
                }
            };
            if let Some(path) = &args.out {
                if let Err(error) = write_owner_only(path, &line) {
                    eprintln!("{error}");
                    std::process::exit(2);
                }
            } else {
                println!("{line}");
            }
        }
        "verify" => {
            let args = match parse_verify_args(&argv) {
                Ok(args) => args,
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(2);
                }
            };
            let (verdict, envelope) = match verify_receipt(&args) {
                Ok(result) => result,
                Err(error) => {
                    let code = verify_exit_code(&error);
                    eprintln!("{error}");
                    std::process::exit(code);
                }
            };
            let line = if args.json {
                render_json(&verdict, &envelope)
            } else {
                render_text(&verdict, &envelope)
            };
            println!("{line}");
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXED_NOW: u64 = 1_700_000_000_000;

    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    struct TempData {
        path: PathBuf,
    }

    impl TempData {
        fn new(label: &str) -> Self {
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = env::temp_dir().join(format!(
                "summrise-receipt-t3-{}-{}-{n}",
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
            let path = self.write(IDENTITY_FILE, &format!("{}\n", seed_hex()));
            #[cfg(unix)]
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
                .expect("the fixture seed is owner-only");
        }
    }

    impl Drop for TempData {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn seed_hex() -> String {
        hex_encode(&[0x5au8; 32])
    }

    fn test_key() -> SigningKey {
        SigningKey::from_bytes(&[0x5a; 32])
    }

    fn device_id_for_test() -> String {
        hex_encode(test_key().verifying_key().as_bytes())
    }

    fn row_json(id: &str, command: &str, stdout_preview: &str, stdout_bytes: u64) -> String {
        serde_json::json!({
            "id": id,
            "command": command,
            "args": ["--flag"],
            "cwd": "/tmp/work",
            "exit_code": 0,
            "timed_out": false,
            "duration_ms": 12,
            "started_at_ms": FIXED_NOW,
            "stdout_bytes": stdout_bytes,
            "stderr_bytes": 0,
            "stdout_preview": stdout_preview,
            "stderr_preview": "",
        })
        .to_string()
    }

    #[test]
    fn an_unknown_id_is_refused_without_a_receipt() {
        let dir = TempData::new("unknown-id");
        dir.write_key();
        dir.write(
            HISTORY_FILE,
            &format!("{}\n", row_json("run-known", "echo hi", "ok", 2)),
        );

        // No row means no facts: the reader returns None and issuing refuses by name.
        assert!(read_row(&dir.path, "run-never-started")
            .expect("history reads")
            .is_none());
        assert_eq!(
            issue_envelope(&dir.path, "run-never-started", FIXED_NOW).unwrap_err(),
            IssueError::UnknownRun
        );

        // facts_from only transforms the row it is handed; it never invents one.
        let row = read_row(&dir.path, "run-known")
            .expect("history reads")
            .expect("the known row exists");
        assert!(facts_from(&row, &device_id_for_test(), FIXED_NOW, &row.command).is_ok());
        assert!(read_row(&dir.path, "run-never-started")
            .expect("history reads")
            .is_none());
    }

    #[test]
    fn a_missing_or_insecure_identity_key_is_refused() {
        let missing = TempData::new("missing-key");
        assert!(matches!(
            read_identity(&missing.path),
            Err(IssueError::Identity(_))
        ));
        // A refusal never mints a key.
        assert!(!missing.path.join(IDENTITY_FILE).exists());

        let insecure = TempData::new("insecure-key");
        let path = insecure.write(IDENTITY_FILE, &format!("{}\n", seed_hex()));
        #[cfg(unix)]
        {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644))
                .expect("a world-readable fixture");
            assert!(matches!(
                read_identity(&insecure.path),
                Err(IssueError::Identity(_))
            ));
        }
        // Windows DACL enforcement is unexecuted in this task; no partial ACL check is invented.
        #[cfg(not(unix))]
        let _ = path;
    }

    #[test]
    fn malformed_history_rows_are_skipped_like_the_device_reader() {
        let dir = TempData::new("malformed-rows");
        let valid = row_json("run-valid", "echo hi", "ok", 2);
        dir.write(HISTORY_FILE, &format!("garbage\n{valid}\n"));

        let rows = read_rows(&dir.path).expect("history reads");
        assert_eq!(rows.len(), 1, "a torn line is skipped, the valid row kept");
        assert_eq!(rows[0].id, "run-valid");

        let row = read_row(&dir.path, "run-valid")
            .expect("history reads")
            .expect("the valid row is found");
        assert_eq!(row.id, "run-valid");
        assert!(read_row(&dir.path, "run-never-started")
            .expect("history reads")
            .is_none());

        // Like runs.rs, unknown fields are tolerated rather than denied: a future field cannot
        // make an otherwise readable durable row unusable.
        let mut extra: serde_json::Value =
            serde_json::from_str(&row_json("run-extra", "echo hi", "ok", 2)).expect("valid JSON");
        extra["a_future_field"] = serde_json::Value::Bool(true);
        let extended = TempData::new("extra-field");
        extended.write(HISTORY_FILE, &format!("{extra}\n"));
        let parsed = read_rows(&extended.path).expect("an extra field is tolerated");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, "run-extra");
    }

    #[test]
    fn the_digest_covers_only_the_scrubbed_preview() {
        let preview = "Bearer srm_secret";
        let row: RunRow = serde_json::from_str(&row_json("run-secret", "echo hi", preview, 9_999))
            .expect("a durable row parses");

        let facts =
            facts_from(&row, &device_id_for_test(), FIXED_NOW, "echo hi").expect("valid facts");
        assert_eq!(facts.output_scope, OutputScope::ScrubbedPreviewV1);
        let digest = facts
            .output_sha256
            .as_ref()
            .expect("a scrubbed-preview digest is recorded")
            .clone();
        assert_eq!(digest.len(), 64);
        assert!(digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        assert_eq!(
            digest, "0fc3ff4862e59f10fef8cbdcb524197d6aaf4f5911eb346fcff615fd72040d47",
            "SHA-256 of the exact len-prefixed preview bytes"
        );
        assert!(
            facts.truncated,
            "9999 observed bytes exceed the 17-byte preview"
        );

        // The preview is digested, never emitted: the signed envelope carries only its hash.
        let wire = serde_json::to_string(&sign(&facts, &test_key())).expect("envelope serializes");
        assert!(!wire.contains("Bearer"), "{wire}");
        assert!(!wire.contains("srm_secret"), "{wire}");
    }

    #[test]
    fn the_len_prefixed_digest_input_is_unambiguous() {
        // Two records, stdout first: ascii-decimal UTF-8 BYTE length, ':', raw bytes, then the same
        // for stderr. No record name, no newline, no separator between the two records.
        assert_eq!(digest_input("ab", "c"), "2:ab1:c");
        assert_eq!(digest_input("ab1", "c"), "3:ab11:c");
        assert_ne!(digest_input("ab", "c"), digest_input("ab1", "c"));
        assert_eq!(
            hex_encode(&Sha256::digest(digest_input("ab", "c").as_bytes())),
            "430fb1b4ac43316eca81fab27a1930ab8eff8fef6a1dc7903dce44bbc2790dc5"
        );
        // Lengths are UTF-8 bytes, not characters.
        assert_eq!(digest_input("é", ""), "2:é0:");
        assert_eq!(
            hex_encode(&Sha256::digest(digest_input("é", "").as_bytes())),
            "f48aa107ce279182a70c763fad46fd34c1678a6f48ab90aba1b4d4a95abc0f87"
        );
    }

    #[test]
    fn a_capped_read_accepts_exactly_the_cap() {
        let dir = TempData::new("cap-exact");
        let path = dir.path.join("receipt.json");
        let exact = usize::try_from(RECEIPT_READ_BYTES).expect("a 1 MiB cap fits usize");
        fs::write(&path, vec![b'a'; exact]).expect("a receipt exactly at the cap is written");
        let text = read_capped(&path).expect("the exact cap is accepted");
        assert_eq!(text.len(), exact);
    }

    #[test]
    fn a_capped_read_refuses_one_byte_over() {
        let dir = TempData::new("cap-over");
        let path = dir.path.join("receipt.json");
        let exact = usize::try_from(RECEIPT_READ_BYTES).expect("a 1 MiB cap fits usize");
        fs::write(&path, vec![b'a'; exact + 1]).expect("a receipt one byte over is written");
        assert_eq!(read_capped(&path), Err(VerifyError::Io(VERIFY_TOO_LARGE)));
        let rendered = format!("{}", read_capped(&path).unwrap_err());
        assert!(rendered.contains("too large"), "{rendered}");
        assert!(!rendered.contains("receipt.json"), "{rendered}");
    }

    #[test]
    fn a_capped_read_refuses_invalid_utf8_without_bytes() {
        let dir = TempData::new("cap-utf8");
        let path = dir.path.join("receipt.json");
        fs::write(&path, [0xff, 0xfe]).expect("an invalid UTF-8 receipt is written");
        assert_eq!(read_capped(&path), Err(VerifyError::Io(VERIFY_READ_IO)));
        let rendered = format!("{}", read_capped(&path).unwrap_err());
        assert!(!rendered.contains("0xff"), "{rendered}");
        assert!(!rendered.contains("receipt.json"), "{rendered}");
    }

    #[test]
    fn a_missing_file_is_refused_by_name() {
        let dir = TempData::new("cap-missing");
        let path = dir.path.join("absent.json");
        assert_eq!(read_capped(&path), Err(VerifyError::Io(VERIFY_READ_IO)));
        assert!(!format!("{}", read_capped(&path).unwrap_err()).contains("absent.json"));
    }

    #[test]
    fn run_row_mirrors_the_durable_record_shape() {
        // `capabilities::runs::Record` (runs.rs:193-221) is the durable shape. This binary is a
        // separate crate from the device runtime, so the shape is pinned here as a Record-shaped
        // JSON value and cross-checked against the struct declaration below.
        let mut shape = serde_json::json!({
            "id": "run-parity",
            "command": "echo hi",
            "args": ["--flag", "value"],
            "cwd": "/tmp/work",
            "exit_code": 0,
            "timed_out": false,
            "duration_ms": 12,
            "started_at_ms": 1_700_000_000_000u64,
            "stdout_bytes": 9_999,
            "stderr_bytes": 3,
            "stdout_preview": "ok",
            "stderr_preview": "warn",
        });
        shape["a_future_field"] = serde_json::Value::Bool(true);

        // A Record-shaped row with one unknown field is readable here, as the device reader is:
        // neither struct denies unknown fields, so a future field cannot make it unusable.
        let row: RunRow =
            serde_json::from_value(shape).expect("a Record-shaped row tolerates an unknown field");
        assert_eq!(row.id, "run-parity");
        assert_eq!(row.command, "echo hi");
        assert_eq!(row.args, vec!["--flag", "value"]);
        assert_eq!(row.cwd, "/tmp/work");
        assert_eq!(row.exit_code, Some(0));
        assert!(!row.timed_out);
        assert_eq!(row.duration_ms, 12);
        assert_eq!(row.started_at_ms, 1_700_000_000_000);
        assert_eq!(row.stdout_bytes, 9_999);
        assert_eq!(row.stderr_bytes, 3);
        assert_eq!(row.stdout_preview, "ok");
        assert_eq!(row.stderr_preview, "warn");

        // Reverse direction: RunRow has exactly the durable field names — none missing, none
        // invented. This pins the hand-mirrored boundary called out by review-receipts-t3.md L2.
        let names: std::collections::BTreeSet<String> = serde_json::to_value(&row)
            .expect("a row serializes")
            .as_object()
            .expect("a row is an object")
            .keys()
            .cloned()
            .collect();
        let expected: std::collections::BTreeSet<String> = [
            "id",
            "command",
            "args",
            "cwd",
            "exit_code",
            "timed_out",
            "duration_ms",
            "started_at_ms",
            "stdout_bytes",
            "stderr_bytes",
            "stdout_preview",
            "stderr_preview",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        assert_eq!(names, expected, "RunRow must mirror runs.rs::Record");

        // A rename or an added field in the durable struct cannot drift silently.
        let source = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/capabilities/runs.rs"),
        )
        .expect("the durable record source is readable");
        let start = source
            .find("pub struct Record {")
            .expect("the durable Record is declared");
        let block = &source[start..];
        let end = block.find("\n}").expect("the Record declaration ends");
        let block = &block[..end];
        for name in &expected {
            assert!(
                block.contains(&format!("pub {name}:")),
                "runs.rs::Record lost the field {name}"
            );
        }
    }
}
