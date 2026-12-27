//! The managed browser pack, the one explicit override, and per-launch profile directories.
//!
//! The product's browser is the managed `chrome-headless-shell` pack under
//! `<install>/browser/current`; there is **no discovery of installed Chrome/Edge/Chromium** and no
//! fallback to a system browser. An explicit executable path (`SUMMRISE_CHROME` or
//! `SUMMRISE_BROWSER_PATH` naming an existing file) remains as the test/development override and
//! as the visible-mode configuration — it is a chosen path, never a discovered one.
//!
//! Split out of `capabilities::browser` as a pure move; the parent re-exports `discover_chrome`
//! and imports the helpers its siblings and tests use.

use super::*;

/// How old a leftover profile directory must be before a launch sweeps it.
const PROFILE_MAX_AGE_MS: u64 = 24 * 60 * 60 * 1000;

/// Every name the installer or the offline pack script may lay down for the managed pack.
///
/// The Windows pack carries `.exe`; the Unix packs do not. Both spellings are listed on every
/// platform (a name that is not there costs one `is_file`), so the same resolver serves all three
/// and an installer that lays down either layout is found.
pub(super) const MANAGED_NAMES: &[&str] = &[
    "chrome-headless-shell.exe",
    "chrome.exe",
    "chrome-headless-shell",
    "chrome",
    "Chromium",
];

/// The conventional developer/CI Chrome installs. **Test builds only** — never product discovery.
#[cfg(test)]
pub(super) const TEST_CHROME_CANDIDATES: &[&str] = &[
    "/usr/bin/google-chrome",
    "/usr/bin/google-chrome-stable",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/snap/bin/chromium",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    r"C:\Program Files\Google\Chrome\Application\chrome.exe",
    r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
];

/// An **explicitly configured** browser executable: `SUMMRISE_CHROME` or `SUMMRISE_BROWSER_PATH`,
/// only when it names an existing file.
///
/// The environment variable wins only when it names an existing file; otherwise resolution continues
/// to the managed pack, so a stale variable on an operator's shell does not hide the product's own
/// browser. This is not a discovery mechanism: no directory is searched.
pub(crate) fn configured_browser() -> Option<PathBuf> {
    for variable in ["SUMMRISE_CHROME", "SUMMRISE_BROWSER_PATH"] {
        if let Some(configured) = std::env::var_os(variable) {
            let path = PathBuf::from(configured);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

/// Resolve without consulting the environment: explicit path first, then the managed pack.
///
/// This is the pure seam the tests and the broker use; production reads [`configured_browser`].
#[allow(dead_code)] // kept as the pure test seam; production discovers through `resolve_chrome`
pub(crate) fn discover_chrome_with(
    install: Option<&Path>,
    configured: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(configured) = configured.filter(|path| path.is_file()) {
        return Some(configured.to_owned());
    }
    install.and_then(managed_chrome)
}

/// The Chrome binary this device would start: the explicit path, then the managed pack.
///
/// There is no system-browser candidate list any more; a machine with only Chrome or Edge installed
/// and no managed pack answers `None` (the browser call refuses with an actionable error).
#[allow(dead_code)] // retained public surface; production resolves through `resolve_chrome`
pub fn discover_chrome(install: Option<&Path>) -> Option<PathBuf> {
    discover_chrome_with(install, configured_browser().as_deref())
}

/// Resolve the headless browser or return the actionable refusal.
///
/// The managed pack is verified when the resolved executable is the pinned Windows pack
/// (`chrome-headless-shell.exe`): the pinned size and digest are the product's integrity gate. A
/// Unix/manual pack without the `.exe` spelling has no digest pin in this crate (the installer
/// scripts seed it), so its presence is the check. A missing pack and a mismatched pinned pack are
/// distinct refusals.
pub(crate) fn resolve_chrome(install: Option<&Path>) -> Result<PathBuf, BrowserError> {
    resolve_chrome_with(install, configured_browser().as_deref())
}

/// The pure resolution seam: an explicit path (only when it exists), then the managed pack.
pub(crate) fn resolve_chrome_with(
    install: Option<&Path>,
    configured: Option<&Path>,
) -> Result<PathBuf, BrowserError> {
    if let Some(configured) = configured.filter(|path| path.is_file()) {
        return Ok(configured.to_owned());
    }
    let Some(install) = install else {
        return Err(BrowserError::ChromeNotFound);
    };
    let Some(managed) = managed_chrome(install) else {
        return Err(BrowserError::ChromeNotFound);
    };
    let is_pinned_executable = managed.file_name().is_some_and(|name| {
        name.to_string_lossy()
            .eq_ignore_ascii_case(crate::update::BROWSER_PACK_EXE)
    });
    if is_pinned_executable {
        let pin = crate::update::BrowserPackPin::default();
        if let crate::update::BrowserPackState::Missing(reason) =
            crate::update::verify_browser_pack(install, &pin)
        {
            return Err(BrowserError::PackInvalid { reason });
        }
    }
    Ok(managed)
}

/// The browser the installer put under `<install>/browser/current`.
///
/// The pack is the product's own browser: it does not depend on what the machine happens to have
/// installed, and on a service account it is the only Chromium that can be trusted to start. The
/// installer preserves `current` across upgrades.
pub(super) fn managed_chrome(install: &Path) -> Option<PathBuf> {
    let current = install.join("browser").join("current");
    MANAGED_NAMES
        .iter()
        .map(|name| current.join(name))
        .find(|path| path.is_file())
}

/// Test-only discovery: the explicit override, then the conventional developer/CI installs.
///
/// Compiled into test builds only. The product never searches these paths.
#[cfg(test)]
pub(super) fn test_chrome() -> Option<PathBuf> {
    discover_chrome(None).or_else(|| {
        TEST_CHROME_CANDIDATES
            .iter()
            .map(PathBuf::from)
            .find(|path| path.is_file())
    })
}

/// A fresh profile directory name for one launch.
///
/// The pid and nanosecond stamp make it unique across processes and restarts; the counter makes it
/// unique within a process even if two launches start in the same clock tick.
pub(super) fn profile_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    format!(
        "run-{}-{nanos}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Remove profile directories a previous process could not remove itself.
///
/// This runs **before** the current launch picks its directory, so it can never remove that one. A
/// directory is removed when it is a day old, or when its `SingletonLock` names no live process.
/// On Unix a directory whose lock names a live process is never touched: that is a Chrome the
/// killed device left running, and deleting its profile would break a browser this device can still
/// observe. Windows cannot read a pid from the lock, so only the age rule applies there.
pub(super) fn sweep_profiles(profiles: &Path) {
    let Ok(entries) = fs::read_dir(profiles) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let path = entry.path();
        let owner = lock_owner_running(&path);
        if owner == Some(true) {
            continue;
        }
        let old = entry
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age >= Duration::from_millis(PROFILE_MAX_AGE_MS));
        let stale_lock = owner == Some(false);
        if old || stale_lock {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

/// Whether the profile's `SingletonLock` names a process this host still has.
///
/// `None` means the platform cannot tell (no `SingletonLock`, or Windows, where only the age rule
/// applies). Chrome writes the lock as a symlink to `<hostname>-<pid>`.
#[cfg(unix)]
fn lock_owner_running(profile: &Path) -> Option<bool> {
    let target = fs::read_link(profile.join("SingletonLock")).ok()?;
    let pid = target
        .to_string_lossy()
        .rsplit('-')
        .next()
        .and_then(|pid| pid.parse::<i32>().ok())?;
    if pid <= 1 {
        return Some(false);
    }
    Some(kill(Pid::from_raw(pid), None).is_ok())
}

/// Windows: the lock format is not a pid, so removal is left to the age rule, the safe direction.
#[cfg(not(unix))]
fn lock_owner_running(_profile: &Path) -> Option<bool> {
    None
}
