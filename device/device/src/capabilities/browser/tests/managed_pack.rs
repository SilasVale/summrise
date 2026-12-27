//! The managed browser pack is the only automatic browser source; resolution tests (pack-present,
//! missing, mismatched, explicit test path, no system fallback). No Chrome is launched here.

use std::fs;

use crate::test_support::TempDir;

use super::*;

/// The installer owns the pack; a machine with no Chrome must use it.
#[test]
fn the_installer_pack_is_a_managed_candidate() {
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

/// No installed Chrome/Edge/Chromium is ever discovered; without the managed pack, resolution is a
/// named refusal naming the pack directory and the installer.
#[test]
fn the_managed_pack_is_the_only_automatic_source() {
    let dir = TempDir::new("browser-no-system-fallback");
    let install = dir.join("install");
    fs::create_dir_all(&install).expect("the install root is creatable");

    assert_eq!(
        discover_chrome_with(Some(&install), None),
        None,
        "no system browser may be adopted when the managed pack is absent"
    );
    assert_eq!(discover_chrome_with(None, None), None);

    let error = resolve_chrome_with(Some(&install), None)
        .expect_err("a missing pack must be refused, not answered by a system browser");
    assert!(matches!(error, BrowserError::ChromeNotFound), "{error:?}");
    let message = error.to_string();
    assert!(message.contains("browser/current"), "{message}");
    assert!(message.contains("installer"), "{message}");
}

/// An explicitly configured executable is still honoured — the CI/development test path and the
/// visible-mode configuration. It is a chosen path, never a discovered one; a stale value falls
/// through to the managed pack.
#[test]
fn an_explicit_test_browser_path_is_honoured_without_a_pack() {
    let dir = TempDir::new("browser-explicit-test-path");
    let install = dir.join("install");
    fs::create_dir_all(&install).expect("the install root is creatable");
    let explicit = dir.join("test-chrome");
    fs::write(&explicit, b"#!/bin/sh\n").expect("the explicit test executable is writable");

    assert_eq!(
        discover_chrome_with(Some(&install), Some(&explicit)),
        Some(explicit.clone()),
        "an explicit test executable needs no pack"
    );
    assert!(
        matches!(
            resolve_chrome_with(Some(&install), Some(&explicit)),
            Ok(path) if path == explicit
        ),
        "the explicit test path resolves without a pack"
    );
    // A stale explicit path does not become a discovery: it falls through to the missing pack.
    let stale = dir.join("no-such-chrome");
    assert!(matches!(
        resolve_chrome_with(Some(&install), Some(&stale)),
        Err(BrowserError::ChromeNotFound)
    ));
}

/// The pinned Windows pack is digest-gated: a file at the pinned name that is not the pinned build
/// is an actionable mismatch refusal, not a launch attempt.
#[test]
fn a_mismatched_pinned_pack_is_refused() {
    let dir = TempDir::new("browser-pack-mismatch");
    let install = dir.join("install");
    let current = install.join("browser").join("current");
    fs::create_dir_all(&current).expect("the pack directory is creatable");
    fs::write(
        current.join("chrome-headless-shell.exe"),
        b"not the pinned browser",
    )
    .expect("the impostor is writable");

    let error = resolve_chrome_with(Some(&install), None)
        .expect_err("an executable at the pinned name must match the pinned size/digest");
    match &error {
        BrowserError::PackInvalid { reason } => {
            assert!(reason.contains("bytes"), "the size is named: {reason}");
        }
        other => panic!("expected PackInvalid, got {other:?}"),
    }
    let message = error.to_string();
    assert!(message.contains("does not match"), "{message}");
    assert!(message.contains("Reinstall"), "{message}");
}

/// A Unix/manual pack has no digest pin in this crate; its presence is the check, and the resolver
/// accepts it. (The pinned executable spelling is the Windows pack; see the mismatch test above.)
#[test]
fn a_unix_pack_name_resolves_without_the_windows_pin() {
    let dir = TempDir::new("browser-unix-pack-resolves");
    let install = dir.join("install");
    let current = install.join("browser").join("current");
    fs::create_dir_all(&current).expect("the pack directory is creatable");
    let shell = current.join("chrome-headless-shell");
    fs::write(&shell, b"a unix pack").expect("the pack executable is writable");

    assert!(
        matches!(
            resolve_chrome_with(Some(&install), None),
            Ok(path) if path == shell
        ),
        "the Unix pack resolves by presence"
    );
}

/// The visible browser is opt-in: absent means headless, `0` means headless, anything else means the
/// operator wants to watch (and page.rs additionally requires an explicitly configured executable).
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

/// `SUMMRISE_BROWSE_ALLOW_SYSTEM_BROWSER` is gone from the broker: there is no system fallback.
#[test]
fn the_broker_has_no_system_browser_switch() {
    let source = include_str!("../../../browse/broker/chrome.rs");
    assert!(
        !source.contains("SUMMRISE_BROWSE_ALLOW_SYSTEM_BROWSER"),
        "the broker must not keep a system-browser fallback switch"
    );
}
