//! Finding Chrome and managing per-launch profile directories.
//!
//! Split out of `capabilities::browser` as a pure move; the parent re-exports
//! `discover_chrome` and imports the helpers its siblings and tests use.

use super::*;

/// How old a leftover profile directory must be before a launch sweeps it.
const PROFILE_MAX_AGE_MS: u64 = 24 * 60 * 60 * 1000;

/// The Chromium executables [`discover_chrome`] tries, in order, when `SUMMRISE_CHROME` names none.
///
/// Edge is Chromium: it takes the same `--headless=new` flags and the same CDP, and Windows 11
/// carries it without Chrome. A machine with only Edge used to answer ChromeNotFound; that is a
/// missing candidate, not a missing browser.
///
/// Paths for both platforms are listed unconditionally: a path for the other platform simply does
/// not exist, so the check stays one `is_file` per candidate and the function is not a `cfg` maze.
pub(super) const CHROME_CANDIDATES: &[&str] = &[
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

/// The Chrome binary this device would start: `SUMMRISE_CHROME`, then the conventional paths.
///
/// The environment variable wins only when it names an existing file; otherwise the search falls
/// through, so a stale variable on an operator's shell does not hide an installed browser.
pub fn discover_chrome(install: Option<&Path>) -> Option<PathBuf> {
    if let Some(configured) = std::env::var_os("SUMMRISE_CHROME") {
        let path = PathBuf::from(configured);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Some(install) = install {
        if let Some(managed) = managed_chrome(install) {
            return Some(managed);
        }
    }
    CHROME_CANDIDATES
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

/// The browser the installer put under `<install>rowser\current`.
///
/// The pack is the product's own browser: it does not depend on what the machine happens to have
/// installed, and on a service account it is the only Chromium that can be trusted to start. The
/// installer preserves `current` across upgrades; a missing pack is a fallback, not an error here.
pub(super) fn managed_chrome(install: &Path) -> Option<PathBuf> {
    let current = install.join("browser").join("current");
    // The Windows pack carries `.exe`; the Unix packs do not. Both spellings are listed on every
    // platform (a name that is not there costs one `is_file`), so the same resolver serves all three
    // and an installer that lays down either layout is found.
    [
        "chrome-headless-shell.exe",
        "chrome.exe",
        "chrome-headless-shell",
        "chrome",
        "Chromium",
    ]
    .into_iter()
    .map(|name| current.join(name))
    .find(|path| path.is_file())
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
