//! Browser and registry tests, and the helpers they share with other modules.
//!
//! Split out of `capabilities::browser` as a pure move; the parent re-exports the two
//! helpers other modules' tests call.

use super::*;

#[cfg(all(test, target_os = "linux"))]
/// Find Chrome for a real-browser test, or make the skip visible and let the caller return.
///
/// This is the **test-only** search (explicit `SUMMRISE_CHROME` first, then the conventional
/// developer/CI installs); the product resolves only the managed pack. A missing Chrome is a failed
/// lane in CI (the runner image has it) and a skip on a
/// developer's box. libtest captures `println!` from a passing test, so the skip is written to
/// the process's stderr descriptor: a plain `cargo test` shows it, not only `--nocapture`. The
/// line is printed once per process however many tests then return.
pub(crate) fn chrome_or_skip() -> Option<PathBuf> {
    match test_chrome() {
        Some(chrome) => Some(chrome),
        None => {
            if std::env::var_os("CI").is_some() {
                panic!(
                    "browser.cdp is tested against a real Chrome, and CI must have one; \
                     set SUMMRISE_CHROME to the executable"
                );
            }
            static ANNOUNCED: std::sync::Once = std::sync::Once::new();
            ANNOUNCED.call_once(|| {
                use std::io::Write as _;

                let line = "SKIP browser.cdp: no test browser was found (set SUMMRISE_CHROME); \
                            the browser tests did not run\n";
                // Write the process's own stderr descriptor, never `fs::write`: that opens with
                // O_TRUNC, so a stderr redirected to a log file loses every earlier line and leaves
                // a sparse NUL hole. `std::io::stderr()` writes fd 2 without truncating and without
                // libtest's capture, which covers `eprintln!` from a passing test.
                if std::io::stderr().write_all(line.as_bytes()).is_err() {
                    eprintln!("{line}");
                }
            });
            None
        }
    }
}

/// Serializes the tests that launch Chrome.
///
/// The capability supports concurrent browsers, but the test process should not prove it by
/// starting four Chromes on a small CI runner: the launches starve each other and every one hits
/// the launch deadline. Production has no such gate.
#[cfg(all(test, target_os = "linux"))]
static LAUNCH_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Take the browser-launch gate for one test, and hold it until the test ends.
#[cfg(all(test, target_os = "linux"))]
pub(crate) async fn launch_gate() -> tokio::sync::MutexGuard<'static, ()> {
    LAUNCH_GATE.lock().await
}

/// List the explicit executable a test found through `SUMMRISE_CHROME` for the whole test and
/// restore the previous value on drop.
///
/// The product resolves only the explicit override or the managed pack; it never searches a
/// system browser. A test that drives `browser.open` through the product door therefore hands the
/// device the Chrome its own test-only search found, exactly as the Windows lifecycle fixture
/// passes `SUMMRISE_CHROME` to the launcher. Callers hold [`launch_gate`] so two browser tests
/// never mutate the process environment at the same time.
#[cfg(all(test, target_os = "linux"))]
pub(crate) struct ExplicitBrowser {
    previous: Option<std::ffi::OsString>,
}

#[cfg(all(test, target_os = "linux"))]
impl ExplicitBrowser {
    pub(crate) fn set(chrome: &Path) -> Self {
        let previous = std::env::var_os("SUMMRISE_CHROME");
        std::env::set_var("SUMMRISE_CHROME", chrome);
        Self { previous }
    }
}

#[cfg(all(test, target_os = "linux"))]
impl Drop for ExplicitBrowser {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var("SUMMRISE_CHROME", value),
            None => std::env::remove_var("SUMMRISE_CHROME"),
        }
    }
}

mod registry_launch_mode_tests;

#[cfg(target_os = "linux")]
mod actions;
#[cfg(target_os = "linux")]
mod cast;
#[cfg(target_os = "linux")]
mod cdp;
#[cfg(target_os = "linux")]
mod fixtures;
#[cfg(target_os = "linux")]
mod launch;
#[cfg(target_os = "linux")]
mod lifecycle;
#[cfg(target_os = "linux")]
mod managed_pack;
#[cfg(target_os = "linux")]
mod ownership;
