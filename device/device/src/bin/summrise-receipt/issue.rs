//! Issuing a receipt: the identity seed, the bounded history, the scrubbed digest, and the
//! envelope written to stdout or an owner-only file.
//!
//! Split from `summrise-receipt.rs` (first cut). `super::*` brings the parent imports.

use super::*;

/// A typed refusal. Every reason is a static string: no seed, path, preview or raw byte is echoed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IssueError {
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
pub(crate) struct RunRow {
    pub(crate) id: String,
    pub(crate) command: String,
    pub(crate) args: Vec<String>,
    pub(crate) cwd: String,
    pub(crate) exit_code: Option<i32>,
    pub(crate) timed_out: bool,
    pub(crate) duration_ms: u64,
    pub(crate) started_at_ms: u64,
    pub(crate) stdout_bytes: u64,
    pub(crate) stderr_bytes: u64,
    /// Credential-scrubbed first characters of stdout, already scrubbed when the row was written.
    pub(crate) stdout_preview: String,
    /// The same for stderr.
    pub(crate) stderr_preview: String,
}

/// Load the device's Ed25519 seed. A refusal never mints a key: this tool cannot create an identity.
pub(crate) fn read_identity(data: &Path) -> Result<SigningKey, IssueError> {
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
pub(crate) fn read_row(data: &Path, id: &str) -> Result<Option<RunRow>, IssueError> {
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
pub(crate) fn read_rows(data: &Path) -> Result<Vec<RunRow>, IssueError> {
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
pub(crate) fn digest_input(stdout_preview: &str, stderr_preview: &str) -> String {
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
pub(crate) fn facts_from(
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
pub(crate) fn issue_envelope(
    data: &Path,
    id: &str,
    issued_at_ms: u64,
) -> Result<ReceiptEnvelope, IssueError> {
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

pub(crate) fn issue_json(data: &Path, id: &str) -> Result<String, IssueError> {
    let envelope = issue_envelope(data, id, now_ms())?;
    serde_json::to_string(&envelope)
        .map_err(|_| IssueError::Io("the receipt cannot be encoded as one JSON line"))
}

pub(crate) struct IssueArgs {
    pub(crate) data: PathBuf,
    pub(crate) id: String,
    pub(crate) out: Option<PathBuf>,
}

pub(crate) fn parse_args(argv: &[String]) -> Result<IssueArgs, IssueError> {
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
pub(crate) fn write_owner_only(path: &Path, line: &str) -> Result<(), IssueError> {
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

/// Refusals (missing run, unusable key, invalid facts) exit 1; usage and I/O errors exit 2.
pub(crate) fn exit_code(error: &IssueError) -> i32 {
    match error {
        IssueError::Usage(_) | IssueError::Io(_) => 2,
        _ => 1,
    }
}
