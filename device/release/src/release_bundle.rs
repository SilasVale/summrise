//! Byte-compatible Rust port of `scripts/stage-release-bundle.py` (py Slice-3, DECISION-1
//! route A): the `--signer` subprocess path and its argv contract are retained verbatim, so a
//! bundle staged by the Python helper verifies here and vice versa. Error strings are the
//! Python `ValueError` messages; the bin front-end adds the `release-bundle: ` prefix and maps
//! every business failure to exit 1 (argparse-shaped usage errors stay exit 2 in the bin).
//!
//! Two seams are deliberately preserved from the Python reader: the recorded-tooling comparison
//! runs before the first signer call, and a signer without `verify-document` is therefore
//! refused by name (as a mismatched CLI pin, or at the `verify-document` call when its own
//! bytes are the recorded ones).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// The five artifact roles, in the Python layout order.
pub const ROLES: [&str; 5] = ["launch", "device", "console", "shell", "setup"];
/// Release sources whose bytes decide what the verifier accepts (Python `RELEASE_SOURCE_FILES`).
pub const RELEASE_SOURCE_FILES: [&str; 5] = [
    "src/verify.rs",
    "src/lib.rs",
    "src/document.rs",
    "src/bin/summrise-release.rs",
    "tests/cli.rs",
];

pub const INVENTORY: &str = "inventory.json";
pub const INVENTORY_SIG: &str = "inventory.sidecar.json";
pub const SUMS: &str = "SHA256SUMS";
pub const READY: &str = "READY";

/// A business failure whose `Display` is the Python helper's message text.
#[derive(Debug)]
pub struct ReleaseBundleError(String);

impl fmt::Display for ReleaseBundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ReleaseBundleError {}

impl From<std::io::Error> for ReleaseBundleError {
    fn from(err: std::io::Error) -> Self {
        ReleaseBundleError(err.to_string())
    }
}

/// Result alias for bundle operations.
pub type Result<T> = std::result::Result<T, ReleaseBundleError>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(ReleaseBundleError(message.into()))
}

fn require(condition: bool, message: impl Into<String>) -> Result<()> {
    if condition {
        Ok(())
    } else {
        fail(message)
    }
}

/// One recorded file: lowercase sha256 hex plus byte length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub sha256: String,
    pub bytes: u64,
}

impl Record {
    fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("bytes".to_string(), Value::from(self.bytes));
        map.insert("sha256".to_string(), Value::String(self.sha256.clone()));
        Value::Object(map)
    }
}

/// Shared `stage`/`verify` arguments (the Python argparse namespace, minus paths already typed).
#[derive(Debug, Clone)]
pub struct BundleArgs {
    pub signer: PathBuf,
    pub out: PathBuf,
    pub version: String,
    pub channel: String,
    pub source_sha: String,
    pub mirror: String,
    pub launcher_pubkey: String,
    pub release_pubkey: String,
    pub min_version: String,
    pub release_source_root: PathBuf,
    pub expected_cli_sha256: Option<String>,
    /// Raw decimal text, mirroring Python's unbounded `int`: validity (positive integer) and
    /// comparison against the recorded length are decided on the decimal string, so absurd
    /// magnitudes refuse as a tooling mismatch instead of overflowing.
    pub expected_cli_bytes: Option<String>,
}

/// `stage`-only arguments.
#[derive(Debug, Clone)]
pub struct StageArgs {
    pub bundle: BundleArgs,
    /// Artifact inputs aligned with [`ROLES`].
    pub inputs: [PathBuf; 5],
    pub launcher_seed: PathBuf,
    pub release_seed: PathBuf,
}

/// `authority`-only arguments.
#[derive(Debug, Clone)]
pub struct AuthorityArgs {
    pub main: PathBuf,
    pub tag_receipt: PathBuf,
    pub ci: PathBuf,
    pub installer: PathBuf,
    pub inventory: PathBuf,
    pub source_sha: String,
    pub checkout_sha: String,
    pub tag: String,
    pub version: String,
    pub channel: String,
    pub installer_run_id: String,
    pub release_before: Option<PathBuf>,
    pub release_after: Option<PathBuf>,
    pub bundle: Option<PathBuf>,
}

fn base_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn is_regular_non_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
}

fn is_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn hash_file(path: &Path) -> Result<Record> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut size: u64 = 0;
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    Ok(Record {
        sha256: hex_lower(&hasher.finalize()),
        bytes: size,
    })
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Python `record()`: stream a regular, non-symlink file; refuse anything else by basename.
pub fn record(path: &Path) -> Result<Record> {
    require(
        is_regular_non_symlink(path),
        format!("not a regular file: {}", base_name(path)),
    )?;
    hash_file(path)
}

fn cli_pin(path: &Path) -> Result<Record> {
    require(
        path.is_file(),
        format!("the trusted CLI is not a regular file: {}", base_name(path)),
    )?;
    hash_file(path)
}

fn source_pins(root: &Path) -> Result<BTreeMap<String, String>> {
    let mut pins = BTreeMap::new();
    for name in RELEASE_SOURCE_FILES {
        let path = root.join(name);
        require(
            is_regular_non_symlink(&path),
            format!("release source pin is missing: {name}"),
        )?;
        pins.insert(name.to_string(), record(&path)?.sha256);
    }
    let lock = root
        .parent()
        .unwrap_or_else(|| Path::new("/"))
        .join("Cargo.lock");
    require(
        is_regular_non_symlink(&lock),
        "release source pin is missing: Cargo.lock",
    )?;
    pins.insert("Cargo.lock".to_string(), record(&lock)?.sha256);
    Ok(pins)
}

struct Tooling {
    cli: Record,
    source: BTreeMap<String, String>,
}

fn tooling_of(bundle: &BundleArgs) -> Result<Tooling> {
    Ok(Tooling {
        cli: cli_pin(&bundle.signer)?,
        source: source_pins(&bundle.release_source_root)?,
    })
}

fn tooling_value(tooling: &Tooling) -> Value {
    let mut source = Map::new();
    for (name, sha) in &tooling.source {
        source.insert(name.clone(), Value::String(sha.clone()));
    }
    let mut map = Map::new();
    map.insert("cli".to_string(), tooling.cli.to_value());
    map.insert("source".to_string(), Value::Object(source));
    Value::Object(map)
}

const PAIR_MESSAGE: &str =
    "the signing CLI pin must be given as a pair: --expected-cli-sha256 and \
     --expected-cli-bytes are both required, or both omitted";

fn check_pin_pair(sha: &Option<String>, bytes: &Option<String>) -> Result<()> {
    require(sha.is_none() == bytes.is_none(), PAIR_MESSAGE)
}

fn is_lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Python `int()` acceptance for the byte-length pin, normalized to a decimal string (no sign,
/// no leading zeros). `None` means "not a positive integer" in the Python helper's sense.
fn positive_int_normalized(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let (negative, digits) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
        || !digits.bytes().all(|b| b.is_ascii_digit() || b == b'_')
    {
        return None;
    }
    let plain: String = digits.chars().filter(|c| *c != '_').collect();
    if plain.bytes().all(|b| b == b'0') {
        return None; // zero is not positive (Python: size > 0)
    }
    if negative {
        return None;
    }
    Some(plain.trim_start_matches('0').to_string())
}

fn check_pin_format(sha: &Option<String>, bytes: &Option<String>) -> Result<()> {
    if let (Some(sha), Some(bytes)) = (sha, bytes) {
        require(
            is_lower_hex(sha, 64),
            "the named signing CLI sha256 is not a lowercase 64-hex digest",
        )?;
        require(
            positive_int_normalized(bytes).is_some(),
            "the named signing CLI byte length is not a positive integer",
        )?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PinRole {
    Reader,
    Writer,
}

fn require_cli_pin_pair(bundle: &BundleArgs, role: PinRole) -> Result<()> {
    let sha = &bundle.expected_cli_sha256;
    let bytes = &bundle.expected_cli_bytes;
    check_pin_pair(sha, bytes)?;
    require(
        sha.is_none() || role == PinRole::Reader,
        "a named signing CLI pin belongs to the reader; the writer records the CLI it uses",
    )?;
    check_pin_format(sha, bytes)
}

fn expected_tooling(bundle: &BundleArgs) -> Result<Value> {
    check_pin_pair(&bundle.expected_cli_sha256, &bundle.expected_cli_bytes)?;
    let mut expected = tooling_value(&tooling_of(bundle)?);
    if let (Some(sha), Some(bytes)) = (&bundle.expected_cli_sha256, &bundle.expected_cli_bytes) {
        check_pin_format(&bundle.expected_cli_sha256, &bundle.expected_cli_bytes)?;
        let normalized = positive_int_normalized(bytes).unwrap_or_default();
        let bytes_value = normalized
            .parse::<u64>()
            .map(Value::from)
            .unwrap_or_else(|_| Value::String(normalized));
        let mut cli = Map::new();
        cli.insert("bytes".to_string(), bytes_value);
        cli.insert("sha256".to_string(), Value::String(sha.clone()));
        expected["cli"] = Value::Object(cli);
    }
    Ok(expected)
}

fn valid_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.bytes().all(|b| b.is_ascii_digit())
                && (p.len() == 1 || !p.starts_with('0'))
        })
}

fn valid_loose_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn valid_mirror(mirror: &str) -> bool {
    if mirror.chars().any(char::is_whitespace) || mirror.ends_with('/') {
        return false;
    }
    match ::url::Url::parse(mirror) {
        Ok(url) => {
            url.scheme() == "https"
                && url.host_str().is_some_and(|h| !h.is_empty())
                && url.username().is_empty()
                && url.password().is_none_or(|p| p.is_empty())
                && url.query().is_none_or(|q| q.is_empty())
                && url.fragment().is_none_or(|f| f.is_empty())
        }
        Err(_) => false,
    }
}

/// Python `metadata()`: validate the seven facts and attach the live tooling pins.
fn metadata_value(bundle: &BundleArgs) -> Result<Value> {
    require(valid_version(&bundle.version), "invalid version")?;
    require(
        valid_loose_version(&bundle.min_version),
        "invalid minimum version",
    )?;
    require(
        bundle.channel == "stable" || bundle.channel == "canary",
        "invalid channel",
    )?;
    require(
        is_lower_hex(&bundle.source_sha, 40),
        "source SHA must be exact lowercase 40-hex commit",
    )?;
    require(
        is_lower_hex(&bundle.launcher_pubkey, 64) && is_lower_hex(&bundle.release_pubkey, 64),
        "invalid public key",
    )?;
    require(
        valid_mirror(&bundle.mirror),
        "mirror must be an HTTPS base without credentials/query/fragment/trailing slash",
    )?;
    require(
        !is_symlink(&bundle.out),
        "output directory must not be a symlink",
    )?;
    let mut map = Map::new();
    map.insert("channel".to_string(), Value::String(bundle.channel.clone()));
    map.insert(
        "minVersion".to_string(),
        Value::String(bundle.min_version.clone()),
    );
    map.insert("mirror".to_string(), Value::String(bundle.mirror.clone()));
    map.insert("schema".to_string(), Value::from(1));
    map.insert(
        "sourceSha".to_string(),
        Value::String(bundle.source_sha.clone()),
    );
    map.insert("tooling".to_string(), tooling_value(&tooling_of(bundle)?));
    map.insert("version".to_string(), Value::String(bundle.version.clone()));
    Ok(Value::Object(map))
}

fn sidecar_name(name: &str) -> String {
    // Python Path(name).with_suffix('.sidecar.json') for the flat names used here.
    match name.rfind('.') {
        Some(i) if i > 0 => format!("{}.sidecar.json", &name[..i]),
        _ => format!("{name}.sidecar.json"),
    }
}

struct Layout {
    artifacts: Vec<(&'static str, String)>,
    doc: String,
    files: BTreeSet<String>,
}

fn layout(version: &str, channel: &str) -> Layout {
    let artifacts: Vec<(&'static str, String)> = ROLES
        .iter()
        .map(|role| {
            let name = if *role == "setup" {
                format!("SummriseSetup-{version}-{channel}.exe")
            } else {
                format!("summrise-{role}-{version}-{channel}.exe")
            };
            (*role, name)
        })
        .collect();
    let doc = format!("release-{version}-{channel}.json");
    let mut files = BTreeSet::new();
    for (_, name) in &artifacts {
        files.insert(name.clone());
        files.insert(sidecar_name(name));
    }
    files.insert(doc.clone());
    files.insert(sidecar_name(&doc));
    Layout {
        artifacts,
        doc,
        files,
    }
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Python `run()`: invoke the signer subprocess, 120s timeout, stdout trimmed on success and
/// `'{cmd} failed (exit {rc}): {stderr}'` on failure.
fn run_signer(signer: &Path, command: &str, args: &[String]) -> Result<String> {
    let mut child = Command::new(signer)
        .arg(command)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout_pipe = child.stdout.take().expect("piped stdout");
    let mut stderr_pipe = child.stderr.take().expect("piped stderr");
    let stdout_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_thread.join();
                    let _ = stderr_thread.join();
                    return fail(format!(
                        "Command '{} {}' timed out after 120 seconds",
                        signer.display(),
                        command
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    };
    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    let code = status.code().unwrap_or(-1);
    require(
        code == 0,
        format!(
            "{command} failed (exit {code}): {}",
            String::from_utf8_lossy(&stderr).trim()
        ),
    )?;
    Ok(String::from_utf8_lossy(&stdout).trim().to_string())
}

fn sign_sidecar(bundle: &BundleArgs, artifact: &str, seed: &Path) -> Result<()> {
    let out = bundle.out.join(artifact);
    run_signer(
        &bundle.signer,
        "sidecar",
        &[
            "--key-file".to_string(),
            path_text(seed),
            "--artifact".to_string(),
            path_text(&out),
            "--version".to_string(),
            bundle.version.clone(),
            "--channel".to_string(),
            bundle.channel.clone(),
            "--out".to_string(),
            path_text(&bundle.out.join(sidecar_name(artifact))),
        ],
    )?;
    Ok(())
}

fn verify_artifact(bundle: &BundleArgs, artifact: &str, public_key: &str) -> Result<()> {
    run_signer(
        &bundle.signer,
        "verify-artifact",
        &[
            "--artifact".to_string(),
            path_text(&bundle.out.join(artifact)),
            "--sidecar".to_string(),
            path_text(&bundle.out.join(sidecar_name(artifact))),
            "--public-key".to_string(),
            public_key.to_string(),
            "--version".to_string(),
            bundle.version.clone(),
            "--channel".to_string(),
            bundle.channel.clone(),
        ],
    )?;
    Ok(())
}

fn sums_text(out: &Path, files: &BTreeSet<String>) -> Result<String> {
    let mut text = String::new();
    for name in files {
        let rec = record(&out.join(name))?;
        text.push_str(&format!("{}  {name}\n", rec.sha256));
    }
    Ok(text)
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

/// Python `json.dumps(value, sort_keys=True, indent=2)` (without the trailing newline).
fn sorted_pretty(value: &Value) -> String {
    serde_json::to_string_pretty(&sort_value(value)).unwrap_or_default()
}

/// Python `open(path, 'x')`: create-new-or-fail text write.
pub fn write_new(path: &Path, text: &str) -> Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

fn read_json(path: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(path)?;
    serde_json::from_str(&text).map_err(|e| ReleaseBundleError(e.to_string()))
}

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|map| map.get(key))
}

/// Verify a staged bundle; on success return the READY text (sha256 of SHA256SUMS + `\n`).
/// Tooling comparison precedes the first signer call, exactly as in the Python reader.
pub fn verify(bundle: &BundleArgs) -> Result<String> {
    require_cli_pin_pair(bundle, PinRole::Reader)?;
    let expected = metadata_value(bundle)?;
    let layout = layout(&bundle.version, &bundle.channel);
    require(bundle.out.is_dir(), "bundle directory is missing")?;
    let mut immutable = layout.files.clone();
    immutable.insert(INVENTORY.to_string());
    immutable.insert(INVENTORY_SIG.to_string());
    let actual: BTreeSet<String> = std::fs::read_dir(&bundle.out)?
        .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<std::result::Result<BTreeSet<String>, std::io::Error>>()?;
    let mut with_sums = immutable.clone();
    with_sums.insert(SUMS.to_string());
    let mut with_ready = with_sums.clone();
    with_ready.insert(READY.to_string());
    require(
        actual == with_sums || actual == with_ready,
        "bundle file set differs",
    )?;
    for name in &actual {
        record(&bundle.out.join(name))?;
    }
    let inventory = read_json(&bundle.out.join(INVENTORY))?;
    let expected_keys: BTreeSet<String> = expected
        .as_object()
        .expect("metadata builds an object")
        .keys()
        .cloned()
        .collect();
    let inventory_keys: BTreeSet<String> = inventory
        .as_object()
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default();
    let mut wanted_keys = expected_keys.clone();
    wanted_keys.insert("artifacts".to_string());
    wanted_keys.insert("files".to_string());
    require(
        inventory.is_object() && inventory_keys == wanted_keys,
        "inventory schema differs",
    )?;
    // Tooling first: no signer capability is consulted before this comparison.
    require(
        get(&inventory, "tooling") == Some(&expected_tooling(bundle)?),
        "recorded tooling pins differ: the CLI bytes or the release source pins are not the ones this bundle names",
    )?;
    verify_artifact(bundle, INVENTORY, &bundle.release_pubkey)?;
    for (key, value) in expected.as_object().expect("object") {
        if key != "tooling" {
            require(
                get(&inventory, key) == Some(value),
                "inventory source/version/channel/mirror differs",
            )?;
        }
    }
    let artifacts_value = {
        let mut map = Map::new();
        for (role, name) in &layout.artifacts {
            map.insert(role.to_string(), Value::String(name.clone()));
        }
        Value::Object(map)
    };
    let files_object = get(&inventory, "files").and_then(Value::as_object);
    let files_match = files_object
        .is_some_and(|map| map.keys().cloned().collect::<BTreeSet<String>>() == layout.files);
    require(
        get(&inventory, "artifacts") == Some(&artifacts_value) && files_match,
        "inventory is incomplete",
    )?;
    let files_map = files_object.expect("checked above");
    for name in &layout.files {
        let rec = record(&bundle.out.join(name))?;
        require(
            files_map.get(name) == Some(&rec.to_value()),
            format!("changed bytes or length: {name}"),
        )?;
    }
    let device_artifact = layout
        .artifacts
        .iter()
        .find(|(role, _)| *role == "device")
        .expect("layout has device")
        .1
        .clone();
    for (_, name) in &layout.artifacts {
        verify_artifact(bundle, name, &bundle.launcher_pubkey)?;
    }
    verify_artifact(bundle, &layout.doc, &bundle.release_pubkey)?;
    run_signer(
        &bundle.signer,
        "verify-document",
        &[
            "--document".to_string(),
            path_text(&bundle.out.join(&layout.doc)),
            "--public-key".to_string(),
            bundle.release_pubkey.clone(),
            "--version".to_string(),
            bundle.version.clone(),
            "--channel".to_string(),
            bundle.channel.clone(),
        ],
    )?;
    let document = read_json(&bundle.out.join(&layout.doc))?;
    let mut policy = Map::new();
    policy.insert(
        "artifactUrl".to_string(),
        Value::String(format!("{}/{device_artifact}", bundle.mirror)),
    );
    policy.insert("channel".to_string(), Value::String(bundle.channel.clone()));
    policy.insert(
        "minVersion".to_string(),
        Value::String(bundle.min_version.clone()),
    );
    policy.insert(
        "sha256".to_string(),
        Value::String(record(&bundle.out.join(&device_artifact))?.sha256),
    );
    policy.insert("version".to_string(), Value::String(bundle.version.clone()));
    // Python evaluates document[k] per policy key (KeyError on a missing key) before the
    // schema-set comparison; preserve that refusal shape.
    for (key, value) in &policy {
        match get(&document, key) {
            Some(actual) if actual == value => {}
            Some(_) => return fail("update document policy differs"),
            None => {
                if document.is_object() {
                    return fail(format!("'{key}'"));
                }
                return fail("update document policy differs");
            }
        }
    }
    let mut wanted_doc_keys: BTreeSet<String> = policy.keys().cloned().collect();
    for extra in ["issuedAtMs", "artifactSignature", "signature"] {
        wanted_doc_keys.insert(extra.to_string());
    }
    let doc_keys: BTreeSet<String> = document
        .as_object()
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default();
    require(
        document.is_object() && doc_keys == wanted_doc_keys,
        "update document schema differs",
    )?;
    let issued_ok = get(&document, "issuedAtMs")
        .is_some_and(|v| v.as_u64().is_some_and(|n| n > 0) || v.as_i64().is_some_and(|n| n > 0));
    require(issued_ok, "invalid document issue time")?;
    for key in ["artifactSignature", "signature"] {
        let shape_ok = get(&document, key)
            .and_then(Value::as_str)
            .is_some_and(|s| is_lower_hex(s, 128));
        require(shape_ok, "invalid update signature shape")?;
    }
    let sums = std::fs::read_to_string(bundle.out.join(SUMS))?;
    require(
        sums == sums_text(&bundle.out, &immutable)?,
        "checksum closure differs",
    )?;
    let ready_text = format!("{}\n", record(&bundle.out.join(SUMS))?.sha256);
    let ready_path = bundle.out.join(READY);
    if ready_path.exists() {
        require(
            std::fs::read_to_string(&ready_path)? == ready_text,
            "READY checksum pin differs",
        )?;
    }
    Ok(ready_text)
}

fn resolve_lenient(path: &Path) -> PathBuf {
    if let Ok(resolved) = std::fs::canonicalize(path) {
        return resolved;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    // Canonicalize the longest existing ancestor, then re-apply the missing suffix.
    let mut existing = absolute.clone();
    let mut suffix: Vec<PathBuf> = Vec::new();
    while !existing.exists() {
        match existing.file_name() {
            Some(name) => {
                suffix.push(PathBuf::from(name));
                match existing.parent() {
                    Some(parent) => existing = parent.to_path_buf(),
                    None => break,
                }
            }
            None => break,
        }
    }
    let mut resolved = std::fs::canonicalize(&existing).unwrap_or(existing);
    for part in suffix.iter().rev() {
        if part.as_os_str() == ".." {
            resolved.pop();
        } else if part.as_os_str() != "." {
            resolved.push(part);
        }
    }
    resolved
}

fn is_inside(inner: &Path, outer: &Path) -> bool {
    // Python: `outer in candidate.parents` (strict ancestors only).
    inner.ancestors().skip(1).any(|a| a == outer)
}

/// Stage a complete bundle and self-verify it, writing READY last (Python `stage()`).
pub fn stage(args: &StageArgs) -> Result<()> {
    let bundle = &args.bundle;
    require_cli_pin_pair(bundle, PinRole::Writer)?;
    let mut facts = metadata_value(bundle)?;
    let out = &bundle.out;
    let out_empty_or_absent = !out.exists()
        || (out.is_dir()
            && std::fs::read_dir(out)
                .map(|mut d| d.next().is_none())
                .unwrap_or(false));
    require(out_empty_or_absent, "output collision; refusing overwrite")?;
    let resolved_inputs: Vec<PathBuf> = args.inputs.iter().map(|p| resolve_lenient(p)).collect();
    let unique: BTreeSet<&PathBuf> = resolved_inputs.iter().collect();
    require(unique.len() == ROLES.len(), "artifact input collision")?;
    let resolved_out = resolve_lenient(out);
    for path in &args.inputs {
        require(
            record(path)?.bytes > 0,
            format!("empty artifact: {}", base_name(path)),
        )?;
        require(
            !is_inside(&resolve_lenient(path), &resolved_out),
            "input is inside destination",
        )?;
    }
    for (seed, expected_pubkey) in [
        (&args.launcher_seed, &bundle.launcher_pubkey),
        (&args.release_seed, &bundle.release_pubkey),
    ] {
        require(
            !is_inside(&resolve_lenient(seed), &resolved_out),
            "seed is inside destination",
        )?;
        let derived = run_signer(
            &bundle.signer,
            "pubkey",
            &["--key-file".to_string(), path_text(seed)],
        )?;
        require(derived == *expected_pubkey, "seed/public key mismatch")?;
    }
    if !out.exists() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(out)?;
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir(out)?;
        }
    }
    let layout = layout(&bundle.version, &bundle.channel);
    for (index, (_, name)) in layout.artifacts.iter().enumerate() {
        let mut src = std::fs::File::open(&args.inputs[index])?;
        let mut dst = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(out.join(name))?;
        std::io::copy(&mut src, &mut dst)?;
        sign_sidecar(bundle, name, &args.launcher_seed)?;
    }
    let device_artifact = layout
        .artifacts
        .iter()
        .find(|(role, _)| *role == "device")
        .expect("layout has device")
        .1
        .clone();
    run_signer(
        &bundle.signer,
        "sign",
        &[
            "--key-file".to_string(),
            path_text(&args.release_seed),
            "--artifact".to_string(),
            path_text(&out.join(&device_artifact)),
            "--version".to_string(),
            bundle.version.clone(),
            "--channel".to_string(),
            bundle.channel.clone(),
            "--url".to_string(),
            format!("{}/{device_artifact}", bundle.mirror),
            "--min-version".to_string(),
            bundle.min_version.clone(),
            "--out".to_string(),
            path_text(&out.join(&layout.doc)),
        ],
    )?;
    sign_sidecar(bundle, &layout.doc, &args.release_seed)?;
    {
        let facts_map = facts.as_object_mut().expect("metadata object");
        let mut artifacts = Map::new();
        for (role, name) in &layout.artifacts {
            artifacts.insert(role.to_string(), Value::String(name.clone()));
        }
        facts_map.insert("artifacts".to_string(), Value::Object(artifacts));
        let mut files = Map::new();
        for name in &layout.files {
            files.insert(name.clone(), record(&out.join(name))?.to_value());
        }
        facts_map.insert("files".to_string(), Value::Object(files));
    }
    write_new(
        &out.join(INVENTORY),
        &format!("{}\n", sorted_pretty(&facts)),
    )?;
    sign_sidecar(bundle, INVENTORY, &args.release_seed)?;
    let mut immutable = layout.files.clone();
    immutable.insert(INVENTORY.to_string());
    immutable.insert(INVENTORY_SIG.to_string());
    write_new(&out.join(SUMS), &sums_text(out, &immutable)?)?;
    let ready_text = verify(bundle)?;
    write_new(&out.join(READY), &ready_text)?;
    Ok(())
}

/// Python `invalidate_ready()`: on a failed verify, remove only this directory's own READY.
pub fn invalidate_ready(out: &Path) -> Result<()> {
    let ready = out.join(READY);
    if out.is_dir() && !is_symlink(out) && ready.is_file() && !is_symlink(&ready) {
        let expected = std::fs::canonicalize(out)?.join(READY);
        require(
            resolve_lenient(&ready) == expected,
            "READY resolved outside destination",
        )?;
        std::fs::remove_file(&ready)?;
    }
    Ok(())
}

fn json_python_str(value: &Value) -> String {
    // The `str(...)` spellings the authority comparison can distinguish.
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn field(value: &Value, key: &str) -> Value {
    get(value, key).cloned().unwrap_or(Value::Null)
}

/// Validate the five authority receipts (and the optional draft-asset trio) agree.
pub fn authority(args: &AuthorityArgs) -> Result<()> {
    let main = read_json(&args.main)?;
    let tag = read_json(&args.tag_receipt)?;
    let ci = read_json(&args.ci)?;
    let installer = read_json(&args.installer)?;
    let inventory = read_json(&args.inventory)?;
    require(
        [
            main.is_object(),
            tag.is_object(),
            ci.is_object(),
            installer.is_object(),
            inventory.is_object(),
        ]
        .iter()
        .all(|b| *b),
        "authority receipt is not an object",
    )?;
    require(
        is_lower_hex(&args.source_sha, 40) && args.checkout_sha == args.source_sha,
        "authority checkout/source SHA differs",
    )?;
    let source = Value::String(args.source_sha.clone());
    require(
        field(&main, "sha") == source
            && field(&tag, "sha") == source
            && field(&ci, "head_sha") == source
            && field(&installer, "head_sha") == source
            && field(&inventory, "sourceSha") == source,
        "authority source SHA differs",
    )?;
    require(
        args.tag == format!("v{}", args.version)
            && field(&inventory, "version") == Value::String(args.version.clone())
            && field(&inventory, "channel") == Value::String(args.channel.clone()),
        "authority tag/version/channel differs",
    )?;
    let ci_expectations: [(&str, &str); 5] = [
        ("head_branch", "main"),
        ("event", "push"),
        ("path", ".github/workflows/ci.yml"),
        ("status", "completed"),
        ("conclusion", "success"),
    ];
    require(
        ci_expectations
            .iter()
            .all(|(k, v)| field(&ci, k) == Value::String((*v).to_string())),
        "authority exact main CI is not successful",
    )?;
    let installer_event_ok = matches!(
        field(&installer, "event"),
        Value::String(ref e) if e == "push" || e == "workflow_dispatch"
    );
    require(
        json_python_str(&field(&installer, "id")) == args.installer_run_id
            && field(&installer, "head_branch") == Value::String(args.tag.clone())
            && field(&installer, "path")
                == Value::String(".github/workflows/installer.yml".to_string())
            && installer_event_ok,
        "authority installer identity differs",
    )?;
    let run_state = (field(&installer, "status"), field(&installer, "conclusion"));
    require(
        run_state == (Value::String("in_progress".to_string()), Value::Null)
            || run_state
                == (
                    Value::String("completed".to_string()),
                    Value::String("success".to_string()),
                ),
        "authority installer run failed or is not running",
    )?;
    let receipts = (&args.release_before, &args.release_after, &args.bundle);
    let any = receipts.0.is_some() || receipts.1.is_some() || receipts.2.is_some();
    let all = receipts.0.is_some() && receipts.1.is_some() && receipts.2.is_some();
    require(
        !any || all,
        "authority asset receipt arguments are incomplete",
    )?;
    if all {
        let snapshots = [
            read_json(receipts.0.as_ref().expect("checked above"))?,
            read_json(receipts.1.as_ref().expect("checked above"))?,
        ];
        let bundle_dir = receipts.2.as_ref().expect("checked above");
        let mut local: BTreeMap<String, u64> = BTreeMap::new();
        for entry in std::fs::read_dir(bundle_dir)? {
            let path = entry?.path();
            local.insert(base_name(&path), record(&path)?.bytes);
        }
        let mut identities: Vec<BTreeMap<String, (Value, Value)>> = Vec::new();
        for snapshot in &snapshots {
            require(
                field(snapshot, "isDraft") == Value::Bool(true)
                    && field(snapshot, "tagName") == Value::String(args.tag.clone()),
                "authority release is not the expected draft",
            )?;
            let assets: Vec<Value> = match get(snapshot, "assets") {
                None => Vec::new(),
                Some(Value::Array(items)) => items.clone(),
                Some(_) => return fail("authority draft file set or sizes differ"),
            };
            let mut found: BTreeMap<String, (Value, Value)> = BTreeMap::new();
            for asset in &assets {
                for key in ["name", "id", "size"] {
                    if !asset.is_object() {
                        return fail("authority draft file set or sizes differ");
                    }
                    if get(asset, key).is_none() {
                        return fail(format!("'{key}'"));
                    }
                }
                let name = match get(asset, "name") {
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => return fail("'name'"),
                };
                found.insert(
                    name,
                    (
                        get(asset, "id").cloned().unwrap_or(Value::Null),
                        get(asset, "size").cloned().unwrap_or(Value::Null),
                    ),
                );
            }
            let distinct_ids: BTreeSet<String> =
                found.values().map(|(id, _)| id.to_string()).collect();
            let sizes_match = {
                let found_sizes: BTreeMap<String, Value> = found
                    .iter()
                    .map(|(k, (_, size))| (k.clone(), size.clone()))
                    .collect();
                let local_values: BTreeMap<String, Value> = local
                    .iter()
                    .map(|(k, size)| (k.clone(), Value::from(*size)))
                    .collect();
                found_sizes == local_values
            };
            require(
                found.len() == assets.len()
                    && distinct_ids.len() == assets.len()
                    && sizes_match
                    && local.values().all(|size| *size > 0),
                "authority draft file set or sizes differ",
            )?;
            identities.push(found);
        }
        require(
            identities[0] == identities[1],
            "authority draft asset identities changed",
        )?;
    }
    Ok(())
}
