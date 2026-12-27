//! The managed browser pack: the pinned headless shell the installer bundles under
//! `<install>/browser/current`.
//!
//! The runtime **never downloads the pack**. The pin is a version and two digests (the zip's for
//! the build-time/offline installer, the executable's for the runtime); the state says whether the
//! installed tree matches it, and the delivery event records what the check found for the audit.
//! The installer (Windows `BROWSER_SOURCE`, Unix `install-browser-pack.sh`) puts the pack in place;
//! startup and the update check only verify it and report `Missing` with an actionable reason, so a
//! browser call can refuse with that reason. The offline [`install_verified_browser_pack`] helper
//! remains for a locally supplied, digest-checked archive; nothing on the network path calls it.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::helpers::{now_ms, sha256_hex};

/// Test fixtures for a release: one fixed signing key and the manifests it signs.
///
/// `--stage`'s tests need the same fixtures as the stager's, and a second hand-rolled signer would
/// be a second spelling of the signed message — exactly the thing this module exists to keep single.
/// The managed browser pack is pinned here, exactly as `installer.yml:248-253` pins it for setup.
/// The zip digest is the build-time/offline archive gate; the executable digest is what proves an
/// already-installed pack is the right one, including packs a setup installed.
pub const BROWSER_PACK_VERSION: &str = "158.0.8120.0";
pub const BROWSER_PACK_ZIP_SHA256: &str =
    "1bdd1b02c008e69d8fdf013a2832fb0ff637a96f4b18e58f46a7ae07b28cc736";
pub const BROWSER_PACK_ZIP_BYTES: u64 = 129_166_143;
pub const BROWSER_PACK_ROOT: &str = "chrome-headless-shell-win64";
pub const BROWSER_PACK_EXE: &str = "chrome-headless-shell.exe";
pub const BROWSER_PACK_EXE_BYTES: u64 = 224_965_632;
pub const BROWSER_PACK_EXE_SHA256: &str =
    "b61a280fd7c690eb5d1d7f28bde3473ea1286c4657e96c5696aabafda94be665";

/// `<install>/browser`, and the pack directory the device's discovery reads.
pub const BROWSER_DIR: &str = "browser";
pub const BROWSER_CURRENT: &str = "current";
#[allow(dead_code)] // used by the offline installer and its tests, not by the runtime path
pub const PACK_STAGE_PREFIX: &str = ".stage-";
#[allow(dead_code)] // used by the offline installer and its tests, not by the runtime path
pub const PACK_OLD_PREFIX: &str = ".old-";

/// The verified facts that decide whether the installed managed pack matches the release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserPackPin {
    pub version: String,
    pub root: String,
    pub exe: String,
    pub zip_sha256: String,
    pub zip_bytes: u64,
    pub exe_sha256: String,
    pub exe_bytes: u64,
}

impl Default for BrowserPackPin {
    fn default() -> Self {
        Self {
            version: BROWSER_PACK_VERSION.to_owned(),
            root: BROWSER_PACK_ROOT.to_owned(),
            exe: BROWSER_PACK_EXE.to_owned(),
            zip_sha256: BROWSER_PACK_ZIP_SHA256.to_owned(),
            zip_bytes: BROWSER_PACK_ZIP_BYTES,
            exe_sha256: BROWSER_PACK_EXE_SHA256.to_owned(),
            exe_bytes: BROWSER_PACK_EXE_BYTES,
        }
    }
}

/// The honest outcome of one pack verification. `Missing` carries the reason: a missing or
/// mismatched pack never turns into a silent "present", and an update still succeeds without a
/// browser while browser calls refuse with that reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowserPackState {
    /// The pack on disk hashes to the pin.
    Present,
    /// A locally supplied, verified pack was installed at `browser/current` by the offline helper
    /// (never on the runtime path).
    #[allow(dead_code)]
    Installed,
    /// No verified pack is installed; `reason` says why (missing or mismatched), and the previous
    /// tree was left alone.
    Missing(String),
}

/// Why a candidate pack could not be verified or installed.
#[allow(dead_code)] // the offline installer's error taxonomy
#[derive(Debug)]
pub enum BrowserPackError {
    WrongSize { expected: u64, actual: u64 },
    WrongSha { expected: String, actual: String },
    MissingExecutable(PathBuf),
    Archive(String),
    Io(io::Error),
}

impl fmt::Display for BrowserPackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongSize { expected, actual } => write!(
                f,
                "the browser pack zip size is {actual} bytes, expected {expected} bytes"
            ),
            Self::WrongSha { expected, actual } => write!(
                f,
                "the browser pack zip sha256 is {actual}, expected {expected}"
            ),
            Self::MissingExecutable(path) => {
                write!(f, "the verified pack has no {}", path.display())
            }
            Self::Archive(detail) => write!(f, "the browser pack zip is unreadable: {detail}"),
            Self::Io(error) => write!(f, "could not write the browser pack to disk: {error}"),
        }
    }
}

impl std::error::Error for BrowserPackError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for BrowserPackError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// `<install>/browser/current` — the directory the device's browser resolution reads.
pub fn browser_current(install: &Path) -> PathBuf {
    install.join(BROWSER_DIR).join(BROWSER_CURRENT)
}

/// Why the installed pack does not match `pin`, or `Ok(())` when it does.
///
/// Size is checked before the digest so a different file of the same length is still caught;
/// both reasons are actionable and never silently accepted.
fn verify_pack_tree(current: &Path, pin: &BrowserPackPin) -> Result<(), String> {
    let exe = current.join(&pin.exe);
    let meta = match fs::metadata(&exe) {
        Ok(meta) => meta,
        Err(_) => {
            return Err(format!(
                "no managed browser pack at {} (the release installer bundles browser/current)",
                exe.display()
            ))
        }
    };
    if !meta.is_file() {
        return Err(format!("{} is not a file", exe.display()));
    }
    if meta.len() != pin.exe_bytes {
        return Err(format!(
            "the browser pack executable {} is {} bytes, expected {} bytes (version {})",
            exe.display(),
            meta.len(),
            pin.exe_bytes,
            pin.version
        ));
    }
    let bytes =
        fs::read(&exe).map_err(|error| format!("could not read {}: {error}", exe.display()))?;
    let actual = sha256_hex(&bytes);
    if !actual.eq_ignore_ascii_case(&pin.exe_sha256) {
        return Err(format!(
            "the browser pack executable sha256 is {actual}, expected {} (version {})",
            pin.exe_sha256, pin.version
        ));
    }
    Ok(())
}

/// Verify the installed managed pack without downloading anything.
///
/// This is the runtime's one pack check: startup and the post-stage check call it, and browser
/// resolution uses it to turn a missing or mismatched pack into an actionable refusal.
pub fn verify_browser_pack(install: &Path, pin: &BrowserPackPin) -> BrowserPackState {
    match verify_pack_tree(&browser_current(install), pin) {
        Ok(()) => BrowserPackState::Present,
        Err(reason) => BrowserPackState::Missing(reason),
    }
}

/// True only when the installed executable's size **and** digest match the pin.
///
/// Size is checked first so a different file of the same length is still caught by the digest.
/// A pack a setup installed years ago is recognized the same way as one this module installed;
/// there is no marker to go stale and no fetch to retry.
#[allow(dead_code)] // offline helper; the runtime calls `verify_browser_pack`
pub fn browser_pack_matches(current: &Path, pin: &BrowserPackPin) -> bool {
    verify_pack_tree(current, pin).is_ok()
}

/// Install a locally supplied verified zip into `browser/current` without exposing a partial pack.
///
/// The order is: verify the whole zip (size, then sha256), extract under a temporary sibling,
/// verify the extracted executable, then rename. An existing `current` is moved aside first and
/// moved back if the rename in fails, so both a bad archive and a full disk preserve the old tree.
///
/// This is an offline/recovery helper for an archive the operator already holds; the runtime does
/// not download, and no startup or update path calls it.
#[allow(dead_code)] // offline/recovery helper; nothing on the runtime path calls it
pub fn install_verified_browser_pack(
    install: &Path,
    pin: &BrowserPackPin,
    zip: &[u8],
) -> Result<(), BrowserPackError> {
    let actual_size = zip.len() as u64;
    if actual_size != pin.zip_bytes {
        return Err(BrowserPackError::WrongSize {
            expected: pin.zip_bytes,
            actual: actual_size,
        });
    }
    let actual_sha = sha256_hex(zip);
    if !actual_sha.eq_ignore_ascii_case(&pin.zip_sha256) {
        return Err(BrowserPackError::WrongSha {
            expected: pin.zip_sha256.clone(),
            actual: actual_sha,
        });
    }

    let browser = install.join(BROWSER_DIR);
    fs::create_dir_all(&browser)?;
    let staging = browser.join(format!(
        "{}{}-{}",
        PACK_STAGE_PREFIX,
        std::process::id(),
        now_ms()
    ));
    let result = extract_pack(&staging, pin, zip);
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }

    let current = browser.join(BROWSER_CURRENT);
    if !current.exists() {
        if let Err(error) = fs::rename(&staging, &current) {
            let _ = fs::remove_dir_all(&staging);
            return Err(error.into());
        }
        return Ok(());
    }

    // Windows cannot rename over a non-empty directory. Move the old tree aside, move the new one
    // in, and put the old one back if that fails. Only then is the old tree deleted.
    let old = browser.join(format!(
        "{}{}-{}",
        PACK_OLD_PREFIX,
        std::process::id(),
        now_ms()
    ));
    fs::rename(&current, &old)?;
    if let Err(error) = fs::rename(&staging, &current) {
        let _ = fs::rename(&old, &current);
        let _ = fs::remove_dir_all(&staging);
        return Err(error.into());
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

/// Unpack a verified zip under `staging`, stripping the archive's single top-level directory.
#[allow(dead_code)] // used by the offline installer
fn extract_pack(staging: &Path, pin: &BrowserPackPin, zip: &[u8]) -> Result<(), BrowserPackError> {
    let mut archive = zip::ZipArchive::new(io::Cursor::new(zip))
        .map_err(|error| BrowserPackError::Archive(error.to_string()))?;
    fs::create_dir_all(staging)?;

    // zip 9 returns fallible names: a malformed entry name is an archive error, not a name.
    let names: Vec<String> = archive
        .file_names()
        .map(|name| {
            name.map(|name| name.into_owned())
                .map_err(|error| BrowserPackError::Archive(error.to_string()))
        })
        .collect::<Result<_, _>>()?;
    let strip = names
        .iter()
        .filter_map(|name| name.split('/').next())
        .find(|first| {
            !first.is_empty()
                && names
                    .iter()
                    .all(|name| name.starts_with(&format!("{first}/")))
        })
        .map(str::to_owned);

    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| BrowserPackError::Archive(error.to_string()))?;
        let name = entry
            .name()
            .map_err(|error| BrowserPackError::Archive(error.to_string()))?
            .replace('\\', "/");
        let relative = match &strip {
            Some(prefix) => name.strip_prefix(&format!("{prefix}/")).unwrap_or(&name),
            None => name.as_str(),
        };
        let parts: Vec<&str> = relative
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        if parts
            .iter()
            .any(|part| *part == ".." || part.starts_with('/'))
        {
            return Err(BrowserPackError::Archive(format!("unsafe path {relative}")));
        }
        let destination = parts
            .iter()
            .fold(staging.to_path_buf(), |path, part| path.join(part));
        if entry.is_dir() {
            fs::create_dir_all(&destination)?;
        } else {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut file = fs::File::create(&destination)?;
            io::copy(&mut entry, &mut file)?;
        }
    }

    let exe = staging.join(&pin.exe);
    if !browser_pack_matches(staging, pin) {
        return Err(BrowserPackError::MissingExecutable(exe));
    }
    Ok(())
}

/// Compatibility form retained for older callers/tests: never calls `_fetch`. The fetcher argument is
/// ignored on purpose — the runtime has no third-party pack fetch.
#[allow(dead_code)] // compatibility shim; never fetches, retained for callers/tests
pub async fn ensure_browser_pack<F, Fut>(
    install: &Path,
    pin: BrowserPackPin,
    _fetch: F,
) -> BrowserPackState
where
    F: FnOnce(BrowserPackPin) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, String>>,
{
    verify_browser_pack(install, &pin)
}

/// The structured event name for one managed-pack delivery attempt.
pub const BROWSER_PACK_EVENT: &str = "browser_pack.delivery";

/// Append one pack-delivery row to `<data>/events.jsonl`.
///
/// The row carries the version in effect, the pinned executable digest, the outcome and — for a
/// `Missing` — the reason. `eprintln!` alone is not an audit: the device service's stderr is not
/// persisted, which is why a pack state must be a row. The row
/// goes through the process-wide append lock so it cannot splice into another writer's line;
/// `serde_json` escapes a reason containing a newline, so a detail cannot forge a second row.
pub fn record_browser_pack_delivery(
    data: &Path,
    version: &str,
    pin: &BrowserPackPin,
    state: &BrowserPackState,
) -> io::Result<()> {
    let (outcome, reason, reason_kind) = match state {
        BrowserPackState::Present => ("present", None, "none"),
        BrowserPackState::Installed => ("installed", None, "none"),
        BrowserPackState::Missing(reason) => ("missing", Some(reason.as_str()), "pack_delivery"),
    };
    let line = serde_json::json!({
        "event": BROWSER_PACK_EVENT,
        "ts_ms": now_ms(),
        "version": version,
        "pack_version": pin.version,
        "exe_sha256": pin.exe_sha256,
        "outcome": outcome,
        "reason": reason,
        "reason_kind": reason_kind,
        "run_id": Option::<&str>::None,
    });
    let mut text = line.to_string();
    text.push('\n');
    fs::create_dir_all(data)?;
    crate::event_log::append_line(&data.join("events.jsonl"), &text, None)
}

/// Verify the installed pack and persist the outcome as a delivery event.
///
/// This is the audited form of [`verify_browser_pack`]. It is used once after a version swap is in
/// effect: a `Present` from staging says nothing about the pack at the moment the new version
/// starts. The check is idempotent and never touches the network.
pub async fn verify_browser_pack_audited(
    install: &Path,
    data: &Path,
    version: &str,
    pin: BrowserPackPin,
) -> BrowserPackState {
    let state = verify_browser_pack(install, &pin);
    if let Err(error) = record_browser_pack_delivery(data, version, &pin, &state) {
        eprintln!("summrise-device: cannot record the managed browser pack delivery: {error}");
    }
    eprintln!("summrise-device: managed browser pack: {state:?}");
    state
}

/// Compatibility form retained for the current start path: delegates to the verification-only
/// audit and never calls `_fetch`.
#[allow(dead_code)] // compatibility shim; delegates to the verification-only audit
pub async fn ensure_browser_pack_audited<F, Fut>(
    install: &Path,
    data: &Path,
    version: &str,
    pin: BrowserPackPin,
    _fetch: F,
) -> BrowserPackState
where
    F: FnOnce(BrowserPackPin) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, String>>,
{
    verify_browser_pack_audited(install, data, version, pin).await
}
