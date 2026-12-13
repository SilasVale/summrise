//! The managed browser pack: the pin, the fail-closed download gate, the atomic install
//! under `<install>/browser/current`, and the delivery audit row.
//!
//! The pin is the one `installer.yml`'s setup step installs; the executable digest decides
//! whether what is already on disk is the right pack, so a correct pack is never downloaded
//! again. A failed download or install leaves the previous tree untouched and is reported as
//! [`BrowserPackState::Missing`], never as a silent success.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::shared::{now_ms, sha256_hex};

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

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::{Cursor, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::test_support::TempDir;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    fn pack_zip(dir: &str, exe: &str, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut zip = ZipWriter::new(Cursor::new(&mut out));
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            zip.start_file(format!("{dir}/{exe}"), options).unwrap();
            zip.write_all(bytes).unwrap();
            zip.finish().unwrap();
        }
        out
    }

    fn pin_for(zip: &[u8], exe: &[u8], dir: &str, name: &str) -> BrowserPackPin {
        BrowserPackPin {
            version: "158.0.8120.0".to_owned(),
            url: "https://example.invalid/pack.zip".to_owned(),
            zip_sha256: sha256_hex(zip),
            zip_bytes: zip.len() as u64,
            exe: name.to_owned(),
            exe_bytes: exe.len() as u64,
            exe_sha256: sha256_hex(exe),
            root: dir.to_owned(),
        }
    }

    /// Seed a pack that a previous, trusted install already put at `browser/current`.
    fn seed_pack(install: &Path, pin: &BrowserPackPin, exe: &[u8]) {
        let current = browser_current(install);
        fs::create_dir_all(&current).unwrap();
        fs::write(current.join(&pin.exe), exe).unwrap();
    }

    fn staged_dirs(install: &Path) -> Vec<String> {
        let browser = install.join(BROWSER_DIR);
        if !browser.is_dir() {
            return Vec::new();
        }
        fs::read_dir(browser)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(PACK_STAGE_PREFIX) || name.starts_with(PACK_OLD_PREFIX))
            .collect()
    }

    fn fake_fetch(
        body: Result<Vec<u8>, String>,
    ) -> impl FnOnce(BrowserPackPin) -> std::future::Ready<Result<Vec<u8>, String>> {
        move |_| std::future::ready(body)
    }

    #[tokio::test]
    async fn missing_pack_after_update_is_installed_and_verified() {
        let dir = TempDir::new("pack-missing-installed");
        let install = dir.join("install");
        fs::create_dir_all(&install).unwrap();

        let exe = vec![b'A'; 4096];
        let zip = pack_zip(
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
            &exe,
        );
        let pin = pin_for(
            &zip,
            &exe,
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();

        let state = ensure_browser_pack(&install, pin.clone(), move |pin| {
            seen.fetch_add(1, Ordering::SeqCst);
            let zip = zip.clone();
            let pin = pin.clone();
            async move {
                assert_eq!(pin.zip_bytes, zip.len() as u64);
                Ok(zip)
            }
        })
        .await;

        assert_eq!(state, BrowserPackState::Installed);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            fs::read(browser_current(&install).join(&pin.exe)).unwrap(),
            exe
        );
        assert!(browser_pack_matches(&browser_current(&install), &pin));
        assert!(staged_dirs(&install).is_empty());
    }

    #[tokio::test]
    async fn pack_already_at_the_right_sha_is_not_downloaded_again() {
        let dir = TempDir::new("pack-present");
        let install = dir.join("install");
        fs::create_dir_all(&install).unwrap();

        let exe = vec![b'B'; 1024];
        let zip = pack_zip(
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
            &exe,
        );
        let pin = pin_for(
            &zip,
            &exe,
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
        );
        seed_pack(&install, &pin, &exe);

        let state = ensure_browser_pack(&install, pin, |_| async {
            panic!("a verified pack already on disk must not be downloaded again")
        })
        .await;

        assert_eq!(state, BrowserPackState::Present);
        assert_eq!(
            fs::read(browser_current(&install).join("chrome-headless-shell.exe")).unwrap(),
            exe
        );
    }

    #[tokio::test]
    async fn wrong_sha_fails_closed_and_keeps_the_old_tree() {
        let dir = TempDir::new("pack-wrong-sha");
        let install = dir.join("install");
        fs::create_dir_all(&install).unwrap();

        let old_exe = vec![b'O'; 512];
        let good_exe = vec![b'N'; 512];
        let good_zip = pack_zip(
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
            &good_exe,
        );
        let mut pin = pin_for(
            &good_zip,
            &good_exe,
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
        );
        seed_pack(&install, &pin, &old_exe);
        pin.zip_sha256 = "0".repeat(64);

        let state = ensure_browser_pack(&install, pin, fake_fetch(Ok(good_zip))).await;

        match &state {
            BrowserPackState::Missing(reason) => {
                assert!(reason.contains("sha256"), "clear reason: {reason}");
            }
            other => panic!("a wrong digest must be refused, got {other:?}"),
        }
        assert_eq!(
            fs::read(browser_current(&install).join("chrome-headless-shell.exe")).unwrap(),
            old_exe
        );
        assert!(staged_dirs(&install).is_empty());
    }

    #[tokio::test]
    async fn wrong_size_fails_closed_and_keeps_the_old_tree() {
        let dir = TempDir::new("pack-wrong-size");
        let install = dir.join("install");
        fs::create_dir_all(&install).unwrap();

        let old_exe = vec![b'O'; 512];
        let good_exe = vec![b'N'; 512];
        let zip = pack_zip(
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
            &good_exe,
        );
        let mut pin = pin_for(
            &zip,
            &good_exe,
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
        );
        seed_pack(&install, &pin, &old_exe);
        pin.zip_bytes = zip.len() as u64 + 1;

        let state = ensure_browser_pack(&install, pin, fake_fetch(Ok(zip))).await;

        match &state {
            BrowserPackState::Missing(reason) => {
                assert!(reason.contains("size"), "clear reason: {reason}");
            }
            other => panic!("a wrong size must be refused, got {other:?}"),
        }
        assert_eq!(
            fs::read(browser_current(&install).join("chrome-headless-shell.exe")).unwrap(),
            old_exe
        );
        assert!(staged_dirs(&install).is_empty());
    }

    #[tokio::test]
    async fn download_failure_reports_missing_and_keeps_the_old_tree() {
        let dir = TempDir::new("pack-download-failure");
        let install = dir.join("install");
        fs::create_dir_all(&install).unwrap();

        let old_exe = vec![b'O'; 512];
        let good_exe = vec![b'N'; 512];
        let zip = pack_zip(
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
            &good_exe,
        );
        let pin = pin_for(
            &zip,
            &good_exe,
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
        );
        seed_pack(&install, &pin, &old_exe);

        let state = ensure_browser_pack(&install, pin, fake_fetch(Err("offline".to_owned()))).await;

        match &state {
            BrowserPackState::Missing(reason) => {
                assert!(reason.contains("offline"), "honest reason: {reason}");
            }
            other => panic!("a failed download must report missing, got {other:?}"),
        }
        assert_eq!(
            fs::read(browser_current(&install).join("chrome-headless-shell.exe")).unwrap(),
            old_exe
        );
        assert!(staged_dirs(&install).is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn disk_failure_reports_missing_and_keeps_the_old_tree() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new("pack-disk-failure");
        let install = dir.join("install");
        fs::create_dir_all(&install).unwrap();

        let old_exe = vec![b'O'; 512];
        let good_exe = vec![b'N'; 512];
        let zip = pack_zip(
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
            &good_exe,
        );
        let pin = pin_for(
            &zip,
            &good_exe,
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
        );
        seed_pack(&install, &pin, &old_exe);

        let browser = install.join(BROWSER_DIR);
        let mode = fs::metadata(&browser).unwrap().permissions().mode();
        fs::set_permissions(&browser, fs::Permissions::from_mode(0o500)).unwrap();
        let state = ensure_browser_pack(&install, pin, fake_fetch(Ok(zip))).await;
        fs::set_permissions(&browser, fs::Permissions::from_mode(mode)).unwrap();

        match &state {
            BrowserPackState::Missing(reason) => {
                assert!(reason.contains("disk"), "honest reason: {reason}");
            }
            other => panic!("a failed write must report missing, got {other:?}"),
        }
        assert_eq!(
            fs::read(browser_current(&install).join("chrome-headless-shell.exe")).unwrap(),
            old_exe
        );
    }

    /// The delivery audit is a first-class row in `events.jsonl`, not a line on service stderr.
    fn delivery_events(data: &Path) -> Vec<serde_json::Value> {
        let path = data.join("events.jsonl");
        if !path.exists() {
            return Vec::new();
        }
        fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .filter(|row| row["event"] == "browser_pack.delivery")
            .collect()
    }

    /// The staging check saw a present pack; the pack was moved away before the version swap.
    /// The new version's unconditional start check must install it again and record the delivery.
    #[tokio::test]
    async fn staging_present_but_pack_deleted_before_swap_is_installed_after_swap() {
        let dir = TempDir::new("pack-postswap-installed");
        let install = dir.join("install");
        let data = dir.join("data");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(&data).unwrap();

        let exe = vec![b'S'; 4096];
        let zip = pack_zip(
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
            &exe,
        );
        let pin = pin_for(
            &zip,
            &exe,
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
        );
        seed_pack(&install, &pin, &exe);

        // Staging: the pack is still there, so no download is needed.
        let staging = ensure_browser_pack(&install, pin.clone(), |_| async {
            panic!("staging must not download a verified pack")
        })
        .await;
        assert_eq!(staging, BrowserPackState::Present);

        // The pack is moved away between staging and the launcher's version swap.
        fs::remove_dir_all(browser_current(&install)).unwrap();
        assert!(!browser_pack_matches(&browser_current(&install), &pin));

        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let after_swap = ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
            let zip = zip.clone();
            move |pin| {
                seen.fetch_add(1, Ordering::SeqCst);
                let zip = zip.clone();
                let pin = pin.clone();
                async move {
                    assert_eq!(pin.zip_bytes, zip.len() as u64);
                    Ok(zip)
                }
            }
        })
        .await;

        assert_eq!(after_swap, BrowserPackState::Installed);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(browser_pack_matches(&browser_current(&install), &pin));
        assert!(staged_dirs(&install).is_empty());
        let events = delivery_events(&data);
        assert_eq!(
            events.len(),
            1,
            "the swap re-check must be audited: {events:?}"
        );
        assert_eq!(events[0]["event"], "browser_pack.delivery");
        assert_eq!(events[0]["outcome"], "installed");
        assert_eq!(events[0]["version"], "2.0.43");
        assert_eq!(events[0]["exe_sha256"], pin.exe_sha256);
    }

    /// A failed download must be persisted as a Missing event with its honest reason, and must
    /// leave the previous browser tree untouched.
    #[tokio::test]
    async fn download_failure_persists_a_missing_event_and_keeps_the_old_tree() {
        let dir = TempDir::new("pack-postswap-download-failure");
        let install = dir.join("install");
        let data = dir.join("data");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(&data).unwrap();

        let old_exe = vec![b'O'; 512];
        let good_exe = vec![b'N'; 512];
        let zip = pack_zip(
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
            &good_exe,
        );
        let pin = pin_for(
            &zip,
            &good_exe,
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
        );
        seed_pack(&install, &pin, &old_exe);

        let state = ensure_browser_pack_audited(
            &install,
            &data,
            "2.0.43",
            pin,
            fake_fetch(Err("offline".to_owned())),
        )
        .await;

        match &state {
            BrowserPackState::Missing(reason) => {
                assert!(reason.contains("offline"), "honest reason: {reason}");
            }
            other => panic!("a failed download must report missing, got {other:?}"),
        }
        assert_eq!(
            fs::read(browser_current(&install).join("chrome-headless-shell.exe")).unwrap(),
            old_exe
        );
        let events = delivery_events(&data);
        assert_eq!(events.len(), 1, "the failure must be audited: {events:?}");
        assert_eq!(events[0]["outcome"], "missing");
        assert_eq!(events[0]["version"], "2.0.43");
        assert!(events[0]["reason"].as_str().unwrap().contains("offline"));
        assert!(events[0]["reason_kind"].as_str().unwrap().contains("pack"));
    }

    /// A sha match is idempotent: the start check records Present and never fetches the zip again.
    #[tokio::test]
    async fn sha_match_at_start_records_present_without_a_repeat_download() {
        let dir = TempDir::new("pack-postswap-present");
        let install = dir.join("install");
        let data = dir.join("data");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(&data).unwrap();

        let exe = vec![b'P'; 1024];
        let zip = pack_zip(
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
            &exe,
        );
        let pin = pin_for(
            &zip,
            &exe,
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
        );
        seed_pack(&install, &pin, &exe);

        let state =
            ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), |_| async {
                panic!("a verified pack already on disk must not be downloaded again")
            })
            .await;

        assert_eq!(state, BrowserPackState::Present);
        assert!(browser_pack_matches(&browser_current(&install), &pin));
        let events = delivery_events(&data);
        assert_eq!(
            events.len(),
            1,
            "the start check must be audited: {events:?}"
        );
        assert_eq!(events[0]["outcome"], "present");
        assert_eq!(events[0]["version"], "2.0.43");
        assert_eq!(events[0]["exe_sha256"], pin.exe_sha256);
        assert!(events[0].get("reason").is_none() || events[0]["reason"].is_null());
    }

    /// The release runbook compares the delivery row with `service.startedAt`, not with the epoch:
    /// a merely positive `ts_ms` from before this boot would still pass `ts_ms > 0`. Seed the state
    /// document with the boot moment, then assert the row was written at or after that moment.
    #[tokio::test]
    async fn delivery_row_ts_ms_is_not_before_service_started_at() {
        let dir = TempDir::new("pack-delivery-after-start");
        let install = dir.join("install");
        let data = dir.join("data");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(&data).unwrap();

        let exe = vec![b'T'; 1024];
        let zip = pack_zip(
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
            &exe,
        );
        let pin = pin_for(
            &zip,
            &exe,
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
        );
        // The real transition: staging saw a pack, the swap removed it, this start reinstalls it.
        seed_pack(&install, &pin, &exe);
        fs::remove_dir_all(browser_current(&install)).unwrap();

        let started_ms = now_ms();
        let started_at = chrono::DateTime::from_timestamp_millis(started_ms as i64)
            .expect("a real boot moment")
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        fs::write(
            data.join("state.json"),
            format!(
                "{{\"service\":{{\"state\":\"running\",\"pid\":4242,\"startedAt\":\"{started_at}\"}}}}"
            ),
        )
        .unwrap();
        let started_at_ms = chrono::DateTime::parse_from_rfc3339(&started_at)
            .unwrap()
            .timestamp_millis() as u64;
        assert_eq!(started_at_ms, started_ms);

        let state = ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
            let zip = zip.clone();
            move |_pin| {
                let zip = zip.clone();
                async move { Ok(zip) }
            }
        })
        .await;
        assert_eq!(state, BrowserPackState::Installed);

        let events = delivery_events(&data);
        assert_eq!(
            events.len(),
            1,
            "the swap re-check must be audited: {events:?}"
        );
        let ts_ms = events[0]["ts_ms"].as_u64().expect("an epoch-ms stamp");
        assert!(ts_ms > 0, "a stamp alone is not the invariant: {events:?}");
        assert!(
            ts_ms >= started_at_ms,
            "delivery ts_ms {ts_ms} predates service.startedAt {started_at_ms}: {events:?}"
        );
    }

    /// One version's event sequence: an installed pack followed by another start must record a
    /// later `present`, never a later `missing` for that same version.
    #[tokio::test]
    async fn a_later_start_does_not_append_a_missing_row_for_the_same_version() {
        let dir = TempDir::new("pack-no-later-missing");
        let install = dir.join("install");
        let data = dir.join("data");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(&data).unwrap();

        let exe = vec![b'S'; 4096];
        let zip = pack_zip(
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
            &exe,
        );
        let pin = pin_for(
            &zip,
            &exe,
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
        );
        seed_pack(&install, &pin, &exe);
        fs::remove_dir_all(browser_current(&install)).unwrap();

        let first = ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
            let zip = zip.clone();
            move |_pin| {
                let zip = zip.clone();
                async move { Ok(zip) }
            }
        })
        .await;
        assert_eq!(first, BrowserPackState::Installed);

        // A second start finds the installed pack: no fetch, no reinstall, no missing row.
        let fetch_calls = Arc::new(AtomicUsize::new(0));
        let seen = fetch_calls.clone();
        let second = ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
            move |_| {
                seen.fetch_add(1, Ordering::SeqCst);
                async { panic!("an installed pack must not be downloaded again") }
            }
        })
        .await;
        assert_eq!(second, BrowserPackState::Present);
        assert_eq!(fetch_calls.load(Ordering::SeqCst), 0);

        let events = delivery_events(&data);
        assert_eq!(
            events.len(),
            2,
            "one row per start, no extra rows: {events:?}"
        );
        assert_eq!(events[0]["outcome"], "installed");
        assert_eq!(events[1]["outcome"], "present");
        assert!(events[0]["version"] == "2.0.43" && events[1]["version"] == "2.0.43");
        let earlier = events[0]["ts_ms"].as_u64().expect("first stamp");
        let later = events[1]["ts_ms"].as_u64().expect("second stamp");
        assert!(earlier <= later, "the sequence must not go backwards");
        let later_missing: Vec<_> = events
            .iter()
            .filter(|row| row["version"] == "2.0.43" && row["outcome"] == "missing")
            .collect();
        assert!(
            later_missing.is_empty(),
            "no later missing row for the installed version: {later_missing:?}"
        );
        assert!(browser_pack_matches(&browser_current(&install), &pin));
    }

    /// The production bound is ten minutes; the fetcher's `total_timeout` is the seam that lets a
    /// test drive the same behaviour with a stalled local mirror in milliseconds. A timeout must
    /// become an audited `missing` with the old tree intact — never a silent "installed".
    #[tokio::test]
    async fn offline_timeout_is_audited_as_missing_and_keeps_the_old_tree() {
        assert_eq!(
            crate::updater::DEFAULT_TOTAL_TIMEOUT,
            Duration::from_secs(10 * 60)
        );
        let cfg = crate::updater::UpdateConfig {
            allow_plaintext: true,
            connect_timeout: Duration::from_millis(300),
            total_timeout: Duration::from_millis(300),
            ..crate::updater::UpdateConfig::default()
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stalled = tokio::spawn(async move {
            // Accept but never answer: reqwest has to hit the injected total timeout.
            if let Ok((stream, _)) = listener.accept().await {
                let _held = stream;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });

        let dir = TempDir::new("pack-offline-timeout");
        let install = dir.join("install");
        let data = dir.join("data");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(&data).unwrap();

        let old_exe = vec![b'O'; 512];
        let good_exe = vec![b'N'; 512];
        let zip = pack_zip(
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
            &good_exe,
        );
        let mut pin = pin_for(
            &zip,
            &good_exe,
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
        );
        pin.url = format!("http://{addr}/pack.zip");
        seed_pack(&install, &pin, &old_exe);

        let fetcher = crate::updater::BrowserPackFetcher::new(&cfg).unwrap();
        let began = Instant::now();
        let state = ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
            let fetcher = fetcher.clone();
            move |pin| {
                let fetcher = fetcher.clone();
                async move { fetcher.fetch(pin).await }
            }
        })
        .await;
        let elapsed = began.elapsed();
        stalled.abort();

        // The behavioural bound, not the error wording: the fetch must have waited for the
        // injected 300 ms total timeout rather than failing fast, and must have stopped before the
        // stalled server let go at 5 s. (The persisted reason does NOT classify the transport
        // error as a timeout — reqwest's cause is dropped by `UpdateError::Http` — recorded as a
        // finding in pack-fix-test-hardening.md; this test does not assert wording.)
        assert!(
            elapsed >= Duration::from_millis(250) && elapsed < Duration::from_secs(4),
            "the injected total timeout must bound the stalled fetch, elapsed {elapsed:?}"
        );
        match &state {
            BrowserPackState::Missing(reason) => {
                assert!(
                    !reason.is_empty(),
                    "a stalled mirror must report an honest reason"
                );
            }
            other => panic!("a timed-out fetch must not install, got {other:?}"),
        }
        assert_eq!(
            fs::read(browser_current(&install).join(&pin.exe)).unwrap(),
            old_exe
        );
        assert!(staged_dirs(&install).is_empty());
        let events = delivery_events(&data);
        assert_eq!(events.len(), 1, "the timeout must be audited: {events:?}");
        assert_eq!(events[0]["outcome"], "missing");
        assert_eq!(events[0]["version"], "2.0.43");
        assert_eq!(events[0]["exe_sha256"], pin.exe_sha256);
        assert!(events[0]["reason"]
            .as_str()
            .unwrap()
            .contains("browser pack download failed"));
    }

    /// Two starts that find an intact pack are both `Present`: neither installs, so a repeated or
    /// overlapping start cannot install twice. (The missing-pack race is a separate, documented
    /// limitation — the two start paths have no shared mutex — and is not asserted here.)
    #[tokio::test]
    async fn concurrent_starts_on_an_intact_pack_do_not_install_twice() {
        let dir = TempDir::new("pack-concurrent-present");
        let install = dir.join("install");
        let data = dir.join("data");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(&data).unwrap();

        let exe = vec![b'C'; 1024];
        let zip = pack_zip(
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
            &exe,
        );
        let pin = pin_for(
            &zip,
            &exe,
            "chrome-headless-shell-win64",
            "chrome-headless-shell.exe",
        );
        seed_pack(&install, &pin, &exe);

        let calls = Arc::new(AtomicUsize::new(0));
        let first_seen = calls.clone();
        let second_seen = calls.clone();
        let (first, second) = tokio::join!(
            ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
                move |_| {
                    first_seen.fetch_add(1, Ordering::SeqCst);
                    async { panic!("an intact pack must never be downloaded") }
                }
            }),
            ensure_browser_pack_audited(&install, &data, "2.0.43", pin.clone(), {
                move |_| {
                    second_seen.fetch_add(1, Ordering::SeqCst);
                    async { panic!("an intact pack must never be downloaded") }
                }
            })
        );

        assert_eq!(first, BrowserPackState::Present);
        assert_eq!(second, BrowserPackState::Present);
        assert_eq!(calls.load(Ordering::SeqCst), 0, "neither start downloaded");
        let events = delivery_events(&data);
        assert_eq!(events.len(), 2, "one audited row per start: {events:?}");
        assert!(events
            .iter()
            .all(|row| row["outcome"] == "present" && row["version"] == "2.0.43"));
        assert_eq!(
            events
                .iter()
                .filter(|row| row["outcome"] == "installed")
                .count(),
            0,
            "no install happened, so nothing could install twice"
        );
        assert!(browser_pack_matches(&browser_current(&install), &pin));
    }
}
