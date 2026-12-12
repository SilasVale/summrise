//! Browser lifecycle tests, moved out of `browser::tests` as a pure move.

use std::fs;
use std::path::Path;

use crate::test_support::TempDir;

use super::fixtures::*;
use super::*;

#[tokio::test]
async fn stopped_reads_never_relaunch_chrome_but_explicit_open_does() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-stopped-reads") else {
        return;
    };
    let target = registry
        .open_owned(&data_url(FIRST_TITLE), Some("session-a".to_owned()))
        .await
        .expect("the explicit open starts Chrome");
    let pid = registry.pid().expect("Chrome is live");
    assert!(registry.shutdown().await);
    assert!(registry.pid().is_none());

    for error in [
        registry.list_for_session(Some("session-a")).await.err(),
        registry
            .cast_for_session(&target, Some("session-a"))
            .await
            .err(),
        registry
            .screenshot_for_session(&target, Some("session-a"))
            .await
            .err(),
        registry
            .close_for_session(&target, Some("session-a"))
            .await
            .err(),
        registry
            .navigate_for_session(&target, &data_url(SECOND_TITLE), Some("session-a"))
            .await
            .err(),
    ] {
        assert!(matches!(error, Some(BrowserError::Stopped)), "{error:?}");
    }
    assert!(
        registry.pid().is_none(),
        "stale reads must not recreate Chrome"
    );
    assert!(!Path::new(&format!("/proc/{pid}")).exists());

    registry
        .open_owned(&data_url(SECOND_TITLE), Some("session-a".to_owned()))
        .await
        .expect("explicit Open is allowed to relaunch after Stop");
    assert!(registry.pid().is_some());
}

#[tokio::test]
async fn a_launch_lists_one_page_and_shutdown_stops_chrome() {
    let _gate = launch_gate().await;
    let Some((_dir, data, registry)) = fixture("browser-launch") else {
        return;
    };
    let profile = data.join("chrome-profile");

    let targets = registry.list().await.expect("the browser starts and lists");
    let pages: Vec<&TargetInfo> = targets
        .iter()
        .filter(|target| target.kind == "page")
        .collect();
    assert_eq!(
        pages.len(),
        1,
        "a fresh headless Chrome has one page target: {targets:?}"
    );
    assert!(!pages[0].id.is_empty(), "a target has an id");

    let pid = registry.pid().expect("the browser is running");
    assert!(registry.shutdown().await, "a running browser was stopped");
    assert!(
        !Path::new(&format!("/proc/{pid}")).exists(),
        "shutdown reaps the browser process"
    );
    assert_eq!(
        leftover_chrome(&profile).await,
        Vec::<u32>::new(),
        "shutdown leaves no chrome process behind"
    );
    assert!(
        !registry.shutdown().await,
        "shutting down a stopped browser is not an error"
    );

    let target = registry
        .open(&data_url(FIRST_TITLE))
        .await
        .expect("a tool call after shutdown starts Chrome again on the same profile");
    assert!(!target.is_empty());
    registry.shutdown().await;

    let directories: Vec<String> = fs::read_dir(&profile)
        .expect("the profile root exists")
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        directories,
        Vec::<String>::new(),
        "a graceful shutdown removes the profile directory it created"
    );
}

/// A screencast is Chrome pushing JPEG frames; the tool returns the newest one, and a stream
/// nobody asks for can be stopped without waiting for an idle timeout.

#[tokio::test]
async fn dropping_the_registry_kills_chrome_and_nothing_launches_before_a_call() {
    let _gate = launch_gate().await;
    let Some(chrome) = chrome_or_skip() else {
        return;
    };
    let dir = TempDir::new("browser-drop");
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let profile = data.join("chrome-profile");

    {
        let registry = BrowserRegistry::with_chrome(&data, chrome.clone());
        assert_eq!(
            processes_with_profile(&profile),
            Vec::<u32>::new(),
            "a registry launches nothing until a tool call needs a browser"
        );
        registry.list().await.expect("the browser starts");
    }

    assert_eq!(
        leftover_chrome(&profile).await,
        Vec::<u32>::new(),
        "dropping the registry kills the browser and its children"
    );
}

/// A page a tool opened and never closed must not be left holding a port until the process is
/// killed. Shutdown closes every page first, then kills the browser; a kill first would have
/// closed none, which is what the count proves.
#[tokio::test]
async fn shutdown_closes_every_open_target_before_the_browser_dies() {
    let _gate = launch_gate().await;
    let Some((_dir, data, registry)) = fixture("browser-shutdown-targets") else {
        return;
    };
    let profile = data.join("chrome-profile");

    let first = registry
        .open(&data_url("SUMMRISE_SHUTDOWN_FIRST"))
        .await
        .expect("the first page opens");
    let second = registry
        .open(&data_url("SUMMRISE_SHUTDOWN_SECOND"))
        .await
        .expect("the second page opens");
    assert_ne!(first, second, "the two tool calls opened two pages");
    let open_pages = page_count(&registry).await;
    assert!(
        open_pages >= 3,
        "the initial page and the two opened pages are listed: {open_pages}"
    );
    let pid = registry.pid().expect("the browser is running");

    let (stopped, closed) = registry.shutdown_report().await;
    assert!(stopped, "a running browser was stopped");
    assert_eq!(
        closed, open_pages,
        "shutdown closed every page while the browser was still alive; \
         a kill before the closes would have closed none"
    );
    assert!(
        !Path::new(&format!("/proc/{pid}")).exists(),
        "the browser is killed after its pages are closed"
    );
    assert_eq!(
        leftover_chrome(&profile).await,
        Vec::<u32>::new(),
        "shutdown leaves no chrome process behind"
    );
}
