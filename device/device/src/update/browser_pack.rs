//! The managed browser pack: the pinned headless shell the device downloads and installs.
//!
//! The pin is a version, a URL and two digests (the zip's and the executable's); the state says
//! whether the installed tree matches it, and the delivery event records what happened for the
//! audit. The install is staged under a temporary name and renamed into place, so a failed
//! download or extraction keeps the old tree.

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
/// The zip digest is the download gate; the executable digest is what proves an already-installed
/// pack is the right one without downloading it again, including packs a setup installed.
pub const BROWSER_PACK_VERSION: &str = "158.0.8120.0";
pub const BROWSER_PACK_URL: &str = "https://registry.npmmirror.com/-/binary/chrome-for-testing/158.0.8120.0/win64/chrome-headless-shell-win64.zip";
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
pub const PACK_STAGE_PREFIX: &str = ".stage-";
pub const PACK_OLD_PREFIX: &str = ".old-";

/// The verified facts that decide whether a managed pack must be downloaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserPackPin {
    pub version: String,
    pub url: String,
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
            url: BROWSER_PACK_URL.to_owned(),
            root: BROWSER_PACK_ROOT.to_owned(),
            exe: BROWSER_PACK_EXE.to_owned(),
            zip_sha256: BROWSER_PACK_ZIP_SHA256.to_owned(),
            zip_bytes: BROWSER_PACK_ZIP_BYTES,
            exe_sha256: BROWSER_PACK_EXE_SHA256.to_owned(),
            exe_bytes: BROWSER_PACK_EXE_BYTES,
        }
    }
}

/// The honest outcome of one pack-delivery attempt. `Missing` carries the reason: a failed pack
/// never turns into a silent "installed", and an update still succeeds without a browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowserPackState {
    /// The pack on disk already hashes to the pin; nothing was downloaded.
    Present,
    /// A downloaded, verified pack was installed at `browser/current`.
    Installed,
    /// No verified pack is installed; `reason` says why, and the previous tree was left alone.
    Missing(String),
}

/// Why a candidate pack could not be verified or installed.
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

/// `<install>/browser/current` — the directory the device's `discover_chrome` reads.
pub fn browser_current(install: &Path) -> PathBuf {
    install.join(BROWSER_DIR).join(BROWSER_CURRENT)
}

/// True only when the installed executable's size **and** digest match the pin.
///
/// Size is checked first so a different file of the same length is still caught by the digest.
/// A pack a setup installed years ago is recognized the same way as one this module installed;
/// there is no marker to go stale and no re-download of a pack that is already correct.
pub fn browser_pack_matches(current: &Path, pin: &BrowserPackPin) -> bool {
    let exe = current.join(&pin.exe);
    let Ok(meta) = fs::metadata(&exe) else {
        return false;
    };
    if !meta.is_file() || meta.len() != pin.exe_bytes {
        return false;
    }
    let Ok(bytes) = fs::read(&exe) else {
        return false;
    };
    sha256_hex(&bytes).eq_ignore_ascii_case(&pin.exe_sha256)
}

/// Install a verified zip into `browser/current` without ever exposing a partial pack.
///
/// The order is: verify the whole zip (size, then sha256), extract under a temporary sibling,
/// verify the extracted executable, then rename. An existing `current` is moved aside first and
/// moved back if the rename in fails, so both a bad download and a full disk preserve the old tree.
fn install_browser_pack(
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

/// Check the pinned pack, download it only when missing, and report what happened.
///
/// The fetcher is injected so the verification and atomic-install rules are testable without a
/// 129 MB network body. In production it is the release HTTP client reading `pin.url`.
pub async fn ensure_browser_pack<F, Fut>(
    install: &Path,
    pin: BrowserPackPin,
    fetch: F,
) -> BrowserPackState
where
    F: FnOnce(BrowserPackPin) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, String>>,
{
    let current = browser_current(install);
    if browser_pack_matches(&current, &pin) {
        return BrowserPackState::Present;
    }

    let zip = match fetch(pin.clone()).await {
        Ok(zip) => zip,
        Err(reason) => {
            return BrowserPackState::Missing(format!("browser pack download failed: {reason}"))
        }
    };
    match install_browser_pack(install, &pin, &zip) {
        Ok(()) => BrowserPackState::Installed,
        Err(error) => BrowserPackState::Missing(format!("browser pack install failed: {error}")),
    }
}

/// The structured event name for one managed-pack delivery attempt.
pub const BROWSER_PACK_EVENT: &str = "browser_pack.delivery";

/// Append one pack-delivery row to `<data>/events.jsonl`.
///
/// The row carries the version in effect, the pinned executable digest, the outcome and — for a
/// `Missing` — the reason. `eprintln!` alone is not an audit: the device service's stderr is not
/// persisted, which is why the 2.0.42 transition left no trace of the delivery decision. The row
/// goes through the process-wide append lock so it cannot splice into another writer's line;
/// `serde_json` escapes a reason containing a newline, so a fetched error cannot forge a second row.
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

/// Check the pinned pack and persist the outcome as a delivery event.
///
/// This is the audited form of [`ensure_browser_pack`]. It is used at staging and, crucially, once
/// more after a version swap is in effect: a `Present` from staging says nothing about the pack at
/// the moment the new version starts. The check itself is idempotent — a sha match returns
/// `Present` without a download — so calling it at both moments is safe and cheap.
pub async fn ensure_browser_pack_audited<F, Fut>(
    install: &Path,
    data: &Path,
    version: &str,
    pin: BrowserPackPin,
    fetch: F,
) -> BrowserPackState
where
    F: FnOnce(BrowserPackPin) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<u8>, String>>,
{
    let state = ensure_browser_pack(install, pin.clone(), fetch).await;
    if let Err(error) = record_browser_pack_delivery(data, version, &pin, &state) {
        eprintln!("summrise-device: cannot record the managed browser pack delivery: {error}");
    }
    eprintln!("summrise-device: managed browser pack: {state:?}");
    state
}
