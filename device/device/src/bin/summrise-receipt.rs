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

/// A typed refusal. Every reason is a static string: no seed, path, preview or raw byte is echoed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IssueError {
    /// The device identity is missing, malformed, not a regular file, or readable by others.
    Identity(&'static str),
    /// A history file could not be read or decoded.
    History(&'static str),
    /// No durable row carries the requested id. Never a defaulted or invented fact set.
    UnknownRun,
    /// The facts derived from the row would not pass core validation, so signing was not attempted.
    Facts(ReceiptError),
    /// The command line was not usable.
    Usage(&'static str),
    /// The caller-chosen receipt file could not be created or written.
    Io(&'static str),
}

impl fmt::Display for IssueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identity(reason) => {
                write!(f, "refused: the device identity cannot be used ({reason})")
            }
            Self::History(reason) => {
                write!(f, "refused: durable history cannot be read ({reason})")
            }
            Self::UnknownRun => f.write_str(
                "refused: no durable run row has that id; re-export after the run is recorded",
            ),
            Self::Facts(error) => write!(f, "refused: {error}"),
            Self::Usage(reason) => f.write_str(reason),
            Self::Io(reason) => write!(f, "I/O error: {reason}"),
        }
    }
}

impl std::error::Error for IssueError {}

/// The durable row shape of `capabilities::runs::Record`, mirrored without linking the device
/// crate. `default` tolerates rows written before a field existed; unknown fields are deliberately
/// allowed so a future field cannot make an older row unreadable.
///
/// NOTE: serde's `deny_unknown_fields` is a flag, not a boolean attribute — writing
/// `deny_unknown_fields = false` would set it TRUE. The attribute is omitted here precisely to mean
/// false, matching the device reader. `the_extra_field_...` assertion in the tests pins this.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct RunRow {
    id: String,
    command: String,
    args: Vec<String>,
    cwd: String,
    exit_code: Option<i32>,
    timed_out: bool,
    duration_ms: u64,
    started_at_ms: u64,
    stdout_bytes: u64,
    stderr_bytes: u64,
    /// Credential-scrubbed first characters of stdout, already scrubbed when the row was written.
    stdout_preview: String,
    /// The same for stderr.
    stderr_preview: String,
}

/// Load the device's Ed25519 seed. A refusal never mints a key: this tool cannot create an identity.
fn read_identity(data: &Path) -> Result<SigningKey, IssueError> {
    let path = data.join(IDENTITY_FILE);
    let metadata = fs::metadata(&path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            IssueError::Identity("identity.key is missing")
        } else {
            IssueError::Identity("identity.key cannot be inspected")
        }
    })?;
    if !metadata.is_file() {
        return Err(IssueError::Identity("identity.key is not a regular file"));
    }
    // Check the mode before reading a single byte, as identity.rs does: a private key that anybody
    // on the box can read is refused whether or not this process would have gone on to use it.
    enforce_owner_only(&metadata)?;
    let text = fs::read_to_string(&path)
        .map_err(|_| IssueError::Identity("identity.key cannot be read"))?;
    let raw = hex_decode(text.trim())
        .map_err(|_| IssueError::Identity("identity.key is not 32 bytes of hex"))?;
    let seed: [u8; SEED_BYTES] = raw
        .try_into()
        .map_err(|_| IssueError::Identity("identity.key is not 32 bytes of hex"))?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Unix: refuse a seed that more than its owner can read (anything beyond 0700 bits set).
#[cfg(unix)]
fn enforce_owner_only(metadata: &fs::Metadata) -> Result<(), IssueError> {
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(IssueError::Identity("identity.key must be mode 0600"));
    }
    Ok(())
}

/// Windows DACL enforcement is unexecuted in this task. The device's own identity loader owns that
/// rule (`identity.rs:234-245`); inventing a partial ACL check here would report green without
/// actually verifying SYSTEM/Administrators-only access, so this build deliberately does not.
#[cfg(not(unix))]
fn enforce_owner_only(_metadata: &fs::Metadata) -> Result<(), IssueError> {
    Ok(())
}

/// Read at most `cap` bytes from the tail of `path`, dropping a partial first line.
/// Mirrors `runs.rs::read_capped` (`:863-890`) exactly: the history is append-only and newest-last.
/// Named separately from the receipt reader below: the two caps and error types are different.
fn read_history_capped(path: &Path, cap: u64) -> Result<Option<String>, IssueError> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(IssueError::History("a history file cannot be opened")),
    };
    let len = file
        .metadata()
        .map_err(|_| IssueError::History("a history file cannot be inspected"))?
        .len();
    let mut text = String::new();
    if len <= cap {
        file.read_to_string(&mut text)
            .map_err(|_| IssueError::History("a history file is not UTF-8"))?;
        return Ok(Some(text));
    }
    file.seek(SeekFrom::Start(len - cap))
        .map_err(|_| IssueError::History("a history file cannot be seeked"))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|_| IssueError::History("a history file cannot be read"))?;
    match bytes.iter().position(|byte| *byte == b'\n') {
        Some(at) => {
            bytes.drain(..=at);
        }
        None => bytes.clear(),
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| IssueError::History("a history file is not UTF-8"))
}

/// The rows of one history file, newest first. Skips empty and malformed lines with the device's
/// own rule (`runs.rs:811-823`): a torn final line from a stopped append must not hide the rest.
fn read_newest_first(path: &Path) -> Result<Vec<RunRow>, IssueError> {
    let text = match read_history_capped(path, HISTORY_READ_BYTES)? {
        Some(text) => text,
        None => return Ok(Vec::new()),
    };
    let mut rows: Vec<RunRow> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    rows.reverse();
    Ok(rows)
}

/// The exact search order of `runs.rs::get` (`:545-559`): current file first, newest row first,
/// then the rotated file; the first id match wins.
fn read_row(data: &Path, id: &str) -> Result<Option<RunRow>, IssueError> {
    for path in [data.join(HISTORY_FILE), data.join(ROTATED_HISTORY_FILE)] {
        for row in read_newest_first(&path)? {
            if row.id == id {
                return Ok(Some(row));
            }
        }
    }
    Ok(None)
}

/// All durable rows, current file first then rotated, each newest first. Used to count exactly what
/// a read saw (the skipped-malformed-lines test); production lookup uses `read_row`.
#[cfg(test)]
fn read_rows(data: &Path) -> Result<Vec<RunRow>, IssueError> {
    let mut rows = read_newest_first(&data.join(HISTORY_FILE))?;
    rows.extend(read_newest_first(&data.join(ROTATED_HISTORY_FILE))?);
    Ok(rows)
}

/// THE digest input, mirrored verbatim by the Node verifier and the cross-language fixture.
///
/// `ascii_decimal(utf8_byte_len(stdout_preview)) ++ ":" ++ stdout_preview_bytes
///  ++ ascii_decimal(utf8_byte_len(stderr_preview)) ++ ":" ++ stderr_preview_bytes`
///
/// - exactly two records, stdout first, then stderr;
/// - each length is the preview's UTF-8 **byte** count (not character count), written as canonical
///   ASCII decimal: no leading zero, no `+`;
/// - `:` is the only separator. There is no record name, no trailing newline, and nothing at all
///   between the end of stdout_preview and the first digit of the stderr length;
/// - a reader consumes the decimal digits up to `:`, then exactly that many bytes, so a preview
///   containing digits, colons or newlines cannot shift the second record.
///
/// Examples pinned in `the_len_prefixed_digest_input_is_unambiguous`:
/// `("ab", "c") -> "2:ab1:c"`, `("ab1", "c") -> "3:ab11:c"`, `("é", "") -> "2:é0:"`.
fn digest_input(stdout_preview: &str, stderr_preview: &str) -> String {
    format!(
        "{}:{}{}:{}",
        stdout_preview.len(),
        stdout_preview,
        stderr_preview.len(),
        stderr_preview
    )
}

fn observed_exceeds_preview(observed: u64, preview: &str) -> bool {
    observed > u64::try_from(preview.len()).unwrap_or(u64::MAX)
}

/// Derive signed facts from one durable row. The observed byte counts are copied verbatim as lower
/// bounds; the only digest is over the two scrubbed previews, and `truncated` says plainly when a
/// preview is shorter than the bytes the device actually observed.
fn facts_from(
    row: &RunRow,
    device_id: &str,
    issued_at_ms: u64,
    command: &str,
) -> Result<ReceiptFacts, IssueError> {
    let digest = hex_encode(&Sha256::digest(digest_input(
        &row.stdout_preview,
        &row.stderr_preview,
    )));
    let facts = ReceiptFacts {
        device_id: device_id.to_owned(),
        run_id: row.id.clone(),
        command: command.to_owned(),
        args: row.args.clone(),
        exit_code: row.exit_code,
        timed_out: row.timed_out,
        duration_ms: row.duration_ms,
        started_at_ms: row.started_at_ms,
        stdout_bytes: row.stdout_bytes,
        stderr_bytes: row.stderr_bytes,
        output_sha256: Some(digest),
        output_scope: OutputScope::ScrubbedPreviewV1,
        truncated: observed_exceeds_preview(row.stdout_bytes, &row.stdout_preview)
            || observed_exceeds_preview(row.stderr_bytes, &row.stderr_preview),
        // The durable row carries no token id: say so rather than fabricating an authorization.
        requested_by: "-".to_owned(),
        issued_at_ms,
    };
    // `sign` is infallible by its binding interface and PANICS on invalid facts. Untrusted history
    // and an operator-supplied command reach here, so validate before any signing can happen.
    canonical_message(&facts).map_err(IssueError::Facts)?;
    Ok(facts)
}

/// device_id is this device's mesh peer id: the lowercase hex of the Ed25519 public half of the
/// same seed the device loads (`identity.rs:352-356`, `mesh.rs:821-837`, `enroll.rs:368`). It is a
/// pure function of the key just read — no config lookup, no download, no trust-on-first-use.
fn issue_envelope(data: &Path, id: &str, issued_at_ms: u64) -> Result<ReceiptEnvelope, IssueError> {
    let key = read_identity(data)?;
    let device_id = hex_encode(key.verifying_key().as_bytes());
    let row = read_row(data, id)?.ok_or(IssueError::UnknownRun)?;
    let facts = facts_from(&row, &device_id, issued_at_ms, &row.command)?;
    Ok(sign(&facts, &key))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn issue_json(data: &Path, id: &str) -> Result<String, IssueError> {
    let envelope = issue_envelope(data, id, now_ms())?;
    serde_json::to_string(&envelope)
        .map_err(|_| IssueError::Io("the receipt cannot be encoded as one JSON line"))
}

struct IssueArgs {
    data: PathBuf,
    id: String,
    out: Option<PathBuf>,
}

fn parse_args(argv: &[String]) -> Result<IssueArgs, IssueError> {
    if argv.first().map(String::as_str) != Some("issue") {
        return Err(IssueError::Usage(ISSUE_USAGE));
    }
    let mut data = None;
    let mut id = None;
    let mut out = None;
    let mut index = 1;
    while index < argv.len() {
        let value = argv.get(index + 1).ok_or(IssueError::Usage(ISSUE_USAGE))?;
        match argv[index].as_str() {
            "--data" if data.is_none() => data = Some(PathBuf::from(value)),
            "--id" if id.is_none() => id = Some(value.clone()),
            "--out" if out.is_none() => out = Some(PathBuf::from(value)),
            _ => return Err(IssueError::Usage(ISSUE_USAGE)),
        }
        index += 2;
    }
    Ok(IssueArgs {
        data: data.ok_or(IssueError::Usage(ISSUE_USAGE))?,
        id: id.ok_or(IssueError::Usage(ISSUE_USAGE))?,
        out,
    })
}

/// Write the one JSON line to a caller-chosen file, created owner-only. On Unix the requested mode
/// is set at creation and re-applied after opening, so an existing file cannot stay world-readable.
fn write_owner_only(path: &Path, line: &str) -> Result<(), IssueError> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|_| IssueError::Io("the receipt file cannot be created"))?;
    file.write_all(line.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .map_err(|_| IssueError::Io("the receipt file cannot be written"))?;
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|_| IssueError::Io("the receipt file cannot be protected"))?;
    // Windows DACL enforcement for an exported receipt is unexecuted, like the identity check.
    Ok(())
}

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
