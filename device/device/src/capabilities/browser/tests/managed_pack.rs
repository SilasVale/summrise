//! The installer browser pack tests, moved out of `browser::tests` as a pure move.

use std::fs;
use std::path::Path;

use crate::test_support::TempDir;

use super::*;

/// The installer owns the pack; a machine with no Chrome must use it before falling back.
#[test]
fn the_installer_pack_is_the_first_managed_candidate() {
    let dir = TempDir::new("browser-managed-pack");
    let install = dir.join("install");
    let current = install.join("browser").join("current");
    fs::create_dir_all(&current).expect("the pack directory is creatable");
    let shell = current.join("chrome-headless-shell.exe");
    fs::write(&shell, b"not a real browser").expect("the pack executable is writable");
    assert_eq!(managed_chrome(&install), Some(shell));
}

/// The Unix pack has no `.exe`; the resolver must not depend on the Windows spelling.
#[test]
fn the_unix_pack_name_is_managed_too() {
    let dir = TempDir::new("browser-managed-pack-unix");
    let install = dir.join("install");
    let current = install.join("browser").join("current");
    fs::create_dir_all(&current).expect("the pack directory is creatable");
    let shell = current.join("chrome-headless-shell");
    fs::write(&shell, b"not a real browser").expect("the pack executable is writable");
    assert_eq!(managed_chrome(&install), Some(shell.clone()));
    assert!(is_headless_shell(&shell));
    assert!(is_headless_shell(Path::new("chrome-headless-shell.exe")));
    assert!(!is_headless_shell(Path::new("chrome")));
}

/// macOS carries Chrome in an application bundle, not `/usr/bin`; the path belongs in the list.
#[test]
fn macos_chrome_is_a_candidate() {
    assert!(
        CHROME_CANDIDATES
            .iter()
            .any(|path| path.contains("Google Chrome.app/Contents/MacOS/Google Chrome")),
        "the macOS bundle path must be a candidate"
    );
}

/// The visible browser is opt-in: absent means headless, `0` means headless, anything else means the
/// operator wants to watch.
#[test]
fn the_visible_browser_is_asked_for_by_name() {
    let os = |text: &str| std::ffi::OsString::from(text);
    assert!(!visible_from(None), "absent means headless");
    assert!(!visible_from(Some(&os("0"))), "0 means headless");
    assert!(visible_from(Some(&os("1"))), "1 asks for the window");
    assert!(
        visible_from(Some(&os("yes"))),
        "any other value asks for it"
    );
}
/// Edge is Chromium and Windows 11 carries it; dropping it from the candidates is how a
/// machine with a working browser answers ChromeNotFound again.
#[test]
fn edge_is_a_candidate_on_windows() {
    assert!(
        CHROME_CANDIDATES
            .iter()
            .any(|path| path.ends_with(r"Microsoft\Edge\Application\msedge.exe")),
        "the Windows candidates must include Edge"
    );
}
