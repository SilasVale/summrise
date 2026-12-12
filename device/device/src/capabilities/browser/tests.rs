//! Browser and registry tests, and the helpers they share with other modules.
//!
//! Split out of `capabilities::browser` as a pure move; the parent re-exports the two
//! helpers other modules' tests call.

use super::*;

#[cfg(all(test, target_os = "linux"))]
/// Find Chrome, or make the skip visible and let the caller return.
///
/// A missing Chrome is a failed lane in CI (the runner image has it) and a skip on a
/// developer's box. libtest captures `println!` from a passing test, so the skip is written to
/// the process's stderr descriptor: a plain `cargo test` shows it, not only `--nocapture`. The
/// line is printed once per process however many tests then return.
pub(crate) fn chrome_or_skip() -> Option<PathBuf> {
    match discover_chrome(None) {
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
                let line = "SKIP browser.cdp: no Chrome/Chromium/Edge was found (set \
                            SUMMRISE_CHROME); the browser tests did not run\n";
                if fs::write("/dev/stderr", line).is_err() {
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

#[cfg(test)]
mod registry_launch_mode_tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn browser_registry_constructors_select_the_intended_launch_path() {
        let dir = TempDir::new("browser-registry-launch-mode");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");

        let production = BrowserRegistry::new(&data, &dir.join("install"));
        assert!(
            production.allow_user_session,
            "the production constructor keeps the operator's visible-browser opt-in"
        );

        let chrome = dir.join("explicit-chrome");
        let explicit = BrowserRegistry::with_chrome(&data, chrome.clone());
        assert!(
            !explicit.allow_user_session,
            "an explicit test executable must never launch the user's session browser"
        );
        assert_eq!(explicit.chrome, Some(chrome));
    }

    #[tokio::test]
    async fn a_known_cross_session_target_is_refused_without_touching_chrome() {
        let dir = TempDir::new("browser-known-owner-refusal");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        let registry =
            BrowserRegistry::with_chrome(&data, PathBuf::from("/nonexistent/summrise-chrome"));
        registry
            .target_owners
            .lock()
            .expect("ownership table")
            .insert("target-a".to_owned(), Some("session-a".to_owned()));

        let error = registry
            .validate_target_for_session("target-a", Some("session-b"))
            .await
            .expect_err("the known owner mismatch is refused");
        assert!(
            matches!(error, BrowserError::TargetSessionMismatch),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_failed_owned_open_does_not_record_target_ownership() {
        let dir = TempDir::new("browser-owned-open-failure");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        let registry =
            BrowserRegistry::with_chrome(&data, PathBuf::from("/nonexistent/summrise-chrome"));

        let error = registry
            .open_owned(
                "data:text/html,<title>not opened</title>",
                Some("session-a".to_owned()),
            )
            .await
            .expect_err("the fixture executable cannot start");
        assert!(matches!(error, BrowserError::Spawn { .. }), "{error:?}");
        assert!(registry
            .target_owners
            .lock()
            .expect("ownership table")
            .is_empty());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod managed_pack {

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

    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use nix::sys::signal::{killpg, Signal};
    use serde_json::json;

    use crate::test_support::TempDir;

    use super::*;

    const FIRST_TITLE: &str = "SUMMRISE_CDP_OK";
    const SECOND_TITLE: &str = "SUMMRISE_CDP_SECOND";

    fn data_url(title: &str) -> String {
        format!("data:text/html,<title>{title}</title>")
    }

    /// A temp directory and a registry that will run `chrome`, or `None` after a visible skip.
    fn fixture(label: &str) -> Option<(TempDir, PathBuf, BrowserRegistry)> {
        let chrome = chrome_or_skip()?;
        let dir = TempDir::new(label);
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let registry = BrowserRegistry::with_chrome(&data, chrome);
        Some((dir, data, registry))
    }

    /// The pids whose command line names this profile: Chrome's children inherit the flag.
    fn processes_with_profile(profile: &Path) -> Vec<u32> {
        let needle = profile.to_string_lossy().into_owned();
        let mut found = Vec::new();
        let Ok(entries) = fs::read_dir("/proc") else {
            return found;
        };
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            if pid == std::process::id() {
                continue;
            }
            let Ok(cmdline) = fs::read(entry.path().join("cmdline")) else {
                continue;
            };
            if String::from_utf8_lossy(&cmdline).contains(&needle) {
                found.push(pid);
            }
        }
        found
    }

    /// Wait for every process named by `profile` to be gone; returns what is left after the bound.
    async fn leftover_chrome(profile: &Path) -> Vec<u32> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let left = processes_with_profile(profile);
            if left.is_empty() || Instant::now() >= deadline {
                return left;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The number of `page` targets Chrome currently lists.
    async fn page_count(registry: &BrowserRegistry) -> usize {
        registry
            .list()
            .await
            .expect("the list reads")
            .iter()
            .filter(|target| target.kind == "page")
            .count()
    }

    /// Wait until Chrome lists `expected` pages; the target list lags a close by a moment.
    async fn pages_settle(registry: &BrowserRegistry, expected: usize) -> usize {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let pages = page_count(registry).await;
            if pages == expected || Instant::now() >= deadline {
                return pages;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    #[tokio::test]
    async fn owned_targets_are_isolated_by_session_and_machine_work() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-owned-targets") else {
            return;
        };

        let target_a = registry
            .open_owned(&data_url(FIRST_TITLE), Some("session-a".to_owned()))
            .await
            .expect("session A opens a tab");
        let target_b = registry
            .open_owned(&data_url(SECOND_TITLE), Some("session-b".to_owned()))
            .await
            .expect("session B opens a tab");
        let machine_target = registry
            .open(&data_url("SUMMRISE_MACHINE_TARGET"))
            .await
            .expect("an unattributed caller opens a Machine tab");

        let ids = async |session: Option<&str>| {
            registry
                .list_for_session(session)
                .await
                .expect("the owned list reads")
                .into_iter()
                .map(|target| target.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(Some("session-a")).await, vec![target_a.clone()]);
        assert_eq!(ids(Some("session-b")).await, vec![target_b.clone()]);
        let machine_ids = ids(None).await;
        assert!(machine_ids.contains(&machine_target));
        assert!(!machine_ids.contains(&target_a) && !machine_ids.contains(&target_b));
        assert!(registry.target_allowed(&target_a, Some("session-a")));
        assert!(!registry.target_allowed(&target_a, Some("session-b")));
        assert!(!registry.target_allowed(&target_a, None));
        assert!(registry.target_allowed(&machine_target, None));
        assert!(!registry.target_allowed(&machine_target, Some("session-a")));

        registry
            .navigate_for_session(
                &target_a,
                &data_url("SUMMRISE_A_NAVIGATED"),
                Some("session-a"),
            )
            .await
            .expect("the owner navigates its own tab");
        registry
            .screenshot_for_session(&target_a, Some("session-a"))
            .await
            .expect("the owner captures its own tab");
        assert!(matches!(
            registry
                .cast_for_session(&target_a, Some("session-b"))
                .await,
            Err(BrowserError::TargetSessionMismatch)
        ));
        assert!(matches!(
            registry
                .navigate_for_session(&target_a, &data_url(FIRST_TITLE), None)
                .await,
            Err(BrowserError::TargetSessionMismatch)
        ));
        assert!(matches!(
            registry
                .screenshot_for_session(&target_b, Some("session-a"))
                .await,
            Err(BrowserError::TargetSessionMismatch)
        ));

        registry
            .close_for_session(&target_b, Some("session-b"))
            .await
            .expect("the owner closes its own tab");
        assert!(!registry.target_allowed(&target_b, Some("session-b")));
        assert!(registry
            .list_for_session(Some("session-b"))
            .await
            .expect("B lists")
            .is_empty());
        assert!(registry.shutdown().await);
        assert!(registry
            .target_owners
            .lock()
            .expect("ownership table")
            .is_empty());
    }

    #[tokio::test]
    async fn a_live_target_with_missing_ownership_is_machine_work() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-missing-owner") else {
            return;
        };
        let target = registry
            .open(&data_url("SUMMRISE_MISSING_OWNER"))
            .await
            .expect("a real target opens");
        registry
            .target_owners
            .lock()
            .expect("ownership table")
            .remove(&target);

        let machine_validation = registry.validate_target_for_session(&target, None).await;
        assert!(
            matches!(machine_validation, Ok(())),
            "{machine_validation:?}"
        );
        assert!(matches!(
            registry
                .validate_target_for_session(&target, Some("session-a"))
                .await,
            Err(BrowserError::TargetSessionMismatch)
        ));
        assert!(matches!(
            registry
                .validate_target_for_session("missing-target", None)
                .await,
            Err(BrowserError::UnknownTarget)
        ));

        let screenshot = registry
            .screenshot_for_session(&target, None)
            .await
            .expect("Machine work captures a live target with missing ownership");
        assert!(!screenshot.data.is_empty());
        let cast = registry
            .cast_for_session(&target, None)
            .await
            .expect("Machine work casts a live target with missing ownership");
        assert!(!cast.data.is_empty());
        registry
            .close_for_session(&target, None)
            .await
            .expect("Machine work closes a live target with missing ownership");
    }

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
    async fn without_a_helper_the_user_session_launch_declines() {
        // No `helper::install` in this process, so the preference must fall through to the service's
        // own launch rather than block or panic.
        assert!(launch_in_the_user_session(500).await.is_none());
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
    async fn a_cast_delivers_the_newest_frame_and_stops() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-cast") else {
            return;
        };

        let target = registry
            .open(&data_url(FIRST_TITLE))
            .await
            .expect("a data URL opens");
        let first = registry.cast(&target).await.expect("a frame arrives");
        assert!(
            first.data.starts_with("/9j/"),
            "a base64 JPEG starts with the JPEG magic: {:?}",
            &first.data[..first.data.len().min(16)]
        );
        assert!(
            first.data.len() > 100,
            "a real frame is more than 100 bytes: {}",
            first.data.len()
        );
        assert!(first.at_ms > 0, "the frame says when it arrived");

        // A second ask is answered by the live stream, not by a new connect: same frame or newer.
        let second = registry
            .cast(&target)
            .await
            .expect("a second frame arrives");
        assert!(second.at_ms >= first.at_ms);

        // Stopping is prompt even though the stream is idle rather than finished.
        assert!(registry.cast_stop(&target).await);
        assert!(
            !registry.cast_stop(&target).await,
            "a stopped stream is not running"
        );

        // Closing the tab ends its stream, and the browser then goes away cleanly.
        registry.close(&target).await.expect("the tab closes");
        assert!(registry.shutdown().await, "the browser was running");
    }

    #[tokio::test]
    async fn open_eval_navigate_screenshot_and_close_round_trip() {
        let _gate = launch_gate().await;
        let Some((_dir, data, registry)) = fixture("browser-round-trip") else {
            return;
        };

        let target = registry
            .open(&data_url(FIRST_TITLE))
            .await
            .expect("a data URL opens");
        assert!(
            registry
                .list()
                .await
                .expect("the list reads")
                .iter()
                .any(|entry| entry.id == target && entry.kind == "page"),
            "the opened tab is a listed page"
        );

        let title = registry
            .eval(&target, "document.title")
            .await
            .expect("the title evaluates");
        assert_eq!(title.kind, "string");
        assert_eq!(
            title.value,
            Some(json!(FIRST_TITLE)),
            "open waited for the load"
        );

        registry
            .navigate(&target, &data_url(SECOND_TITLE))
            .await
            .expect("the tab navigates");
        let title = registry
            .eval(&target, "document.title")
            .await
            .expect("the new title evaluates");
        assert_eq!(
            title.value,
            Some(json!(SECOND_TITLE)),
            "navigate waited for the second document"
        );

        let shot = registry
            .screenshot(&target)
            .await
            .expect("the tab is captured");
        assert!(
            shot.data.starts_with("iVBORw0KGgo"),
            "a base64 PNG starts with the PNG magic: {:?}",
            &shot.data[..shot.data.len().min(16)]
        );
        assert!(
            shot.bytes > 100,
            "a real screenshot is more than 100 bytes: {}",
            shot.bytes
        );

        let error = registry
            .eval(&target, "a_function_that_does_not_exist()")
            .await
            .expect_err("a thrown expression is a refusal");
        assert!(matches!(error, BrowserError::Eval { .. }), "{error:?}");

        let pages = page_count(&registry).await;
        let error = registry
            .open("http://[")
            .await
            .expect_err("Chrome refuses an invalid URL");
        assert!(matches!(error, BrowserError::Protocol { .. }), "{error:?}");
        assert_eq!(
            pages_settle(&registry, pages).await,
            pages,
            "an open whose load failed leaves no tab behind"
        );

        registry.close(&target).await.expect("the tab closes");
        assert_eq!(
            pages_settle(&registry, pages - 1).await,
            pages - 1,
            "a closed tab is not listed"
        );

        let error = registry
            .eval(&target, "document.title")
            .await
            .expect_err("a closed target is gone");
        assert!(matches!(error, BrowserError::UnknownTarget), "{error:?}");

        let error = registry
            .close("not-a-target")
            .await
            .expect_err("an unknown target cannot be closed");
        assert!(matches!(error, BrowserError::UnknownTarget), "{error:?}");

        assert!(registry.shutdown().await, "the browser was running");
        assert_eq!(
            leftover_chrome(&data.join("chrome-profile")).await,
            Vec::<u32>::new(),
            "shutdown leaves no chrome child behind"
        );
    }

    #[tokio::test]
    async fn the_ninth_tab_is_refused() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-tabs-cap") else {
            return;
        };

        let mut pages = registry
            .list()
            .await
            .expect("the browser starts and lists")
            .iter()
            .filter(|target| target.kind == "page")
            .count();
        while pages < MAX_TABS {
            registry
                .open(&data_url(&format!("SUMMRISE_TAB_{pages}")))
                .await
                .unwrap_or_else(|error| panic!("tab {pages}: {error}"));
            pages += 1;
        }

        let error = registry
            .open(&data_url("SUMMRISE_TAB_ONE_TOO_MANY"))
            .await
            .expect_err("one tab over the cap is refused");
        assert!(
            matches!(error, BrowserError::TooManyTabs { max: MAX_TABS }),
            "{error:?}"
        );
        let pages = registry
            .list()
            .await
            .expect("the list reads")
            .iter()
            .filter(|target| target.kind == "page")
            .count();
        assert_eq!(pages, MAX_TABS, "a refused open creates no tab");

        registry.shutdown().await;
    }

    #[tokio::test]
    async fn fragment_navigations_return_without_waiting_for_a_load_event() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-fragment") else {
            return;
        };
        let base = data_url("SUMMRISE_FRAGMENT");
        let target = registry.open(&base).await.expect("the document opens");

        for hash in ["#one", "#two"] {
            let started = Instant::now();
            registry
                .navigate(&target, &format!("{base}{hash}"))
                .await
                .unwrap_or_else(|error| panic!("fragment navigation {hash}: {error}"));
            let elapsed = started.elapsed();
            assert!(
                elapsed < Duration::from_secs(5),
                "a same-document navigation must not wait for a load event: {hash} took {elapsed:?}"
            );
        }

        let hash = registry
            .eval(&target, "location.hash")
            .await
            .expect("the current hash evaluates");
        assert_eq!(hash.value, Some(json!("#two")));

        registry.shutdown().await;
    }

    #[tokio::test]
    async fn a_launch_after_a_leaked_browser_uses_a_fresh_profile() {
        let _gate = launch_gate().await;
        let Some(chrome) = chrome_or_skip() else {
            return;
        };
        let dir = TempDir::new("browser-fresh-profile");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let profiles = data.join("chrome-profile");

        // First launch, with a tab that a second browser must not inherit.
        let first = BrowserRegistry::with_chrome(&data, chrome.clone());
        let leaked_tab = first
            .open(&data_url("SUMMRISE_LEAKED_TAB"))
            .await
            .expect("the first browser opens a tab");
        let mut leaked_ids: Vec<String> = first
            .list()
            .await
            .expect("the first browser lists")
            .into_iter()
            .map(|target| target.id)
            .collect();
        leaked_ids.push(leaked_tab);

        // Take the browser out of the registry and never drop it: this is the device process that
        // was killed while Chrome kept running and kept its profile's lock.
        let browser = first
            .browser
            .lock()
            .await
            .take()
            .expect("the first browser is running");
        let leaked_pid = browser
            .child
            .as_ref()
            .expect("the service started this browser")
            .id();
        std::mem::forget(browser);

        // A failed assertion must not leave the leaked browser running: its own Drop was what was
        // suppressed, so this guard owns the group-kill instead.
        struct LeakedGroup(Option<u32>);
        impl Drop for LeakedGroup {
            fn drop(&mut self) {
                if let Some(pid) = self.0 {
                    let _ = killpg(Pid::from_raw(pid as i32), Signal::SIGKILL);
                }
            }
        }
        let mut leaked = LeakedGroup(Some(leaked_pid));

        // Every launch gets its own profile, so the locked old one cannot wedge this one.
        let second = BrowserRegistry::with_chrome(&data, chrome);
        let targets = second
            .list()
            .await
            .expect("a launch succeeds while the leaked browser still runs");
        assert_eq!(
            targets
                .iter()
                .filter(|target| target.kind == "page")
                .count(),
            1,
            "the second browser has its own single page: {targets:?}"
        );
        assert!(
            !targets.iter().any(|target| leaked_ids.contains(&target.id)),
            "the leaked browser's tabs are not the second browser's: {targets:?}"
        );
        second.shutdown().await;

        // The leaked Chrome is this test's own child; close its group so nothing is left running.
        killpg(Pid::from_raw(leaked_pid as i32), Signal::SIGKILL)
            .expect("the leaked group is killed");
        leaked.0 = None;
        assert_eq!(
            leftover_chrome(&profiles).await,
            Vec::<u32>::new(),
            "the test leaves no chrome behind"
        );
    }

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

    #[tokio::test]
    async fn open_returns_after_the_first_load() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-open-loaded") else {
            return;
        };

        let started = Instant::now();
        let target = registry
            .open(&data_url(FIRST_TITLE))
            .await
            .expect("a data URL opens");
        let elapsed = started.elapsed();
        let title = registry
            .eval(&target, "document.title")
            .await
            .expect("the title evaluates immediately after open");
        assert_eq!(
            title.value,
            Some(json!(FIRST_TITLE)),
            "open returns only after the new document's title is available"
        );
        let state = registry
            .eval(&target, "document.readyState")
            .await
            .expect("readyState evaluates immediately after open");
        assert!(
            matches!(
                state.value.as_ref().and_then(Value::as_str),
                Some("interactive" | "complete")
            ),
            "open waits for the document to finish parsing: {state:?}"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "open must stay well under the command timeout: {elapsed:?}"
        );

        let started = Instant::now();
        let blank = registry
            .open("about:blank")
            .await
            .expect("about:blank opens");
        let href = registry
            .eval(&blank, "location.href")
            .await
            .expect("the href evaluates immediately after open");
        assert_eq!(href.value, Some(json!("about:blank")));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "open of about:blank must stay well under the command timeout"
        );

        registry.shutdown().await;
    }

    #[tokio::test]
    async fn a_url_that_does_not_load_is_a_typed_refusal_and_leaves_no_tab() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-open-failed") else {
            return;
        };
        registry.list().await.expect("the browser starts");
        let pages = page_count(&registry).await;
        // Chrome aborts FTP navigation deterministically. An unreachable HTTP port can spend several
        // seconds in Chrome's network stack before producing the same typed error, which would make
        // the latency assertion measure Chrome's retry policy rather than this client.
        let url = "ftp://127.0.0.1:1/";

        for attempt in 0..2 {
            let started = Instant::now();
            let error = registry
                .open(url)
                .await
                .expect_err("a URL that cannot load is refused");
            assert!(
                matches!(error, BrowserError::Navigation { .. }),
                "attempt {attempt}: {error:?}"
            );
            assert!(
                error.to_string().contains(url),
                "attempt {attempt}: the refusal names the URL: {error}"
            );
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "attempt {attempt}: a refused load is reported within the bound: {:?}",
                started.elapsed()
            );
            assert_eq!(
                pages_settle(&registry, pages).await,
                pages,
                "attempt {attempt}: a failed open closes its tab, so the count does not grow"
            );
        }

        registry.shutdown().await;
    }

    /// Serve one page whose parser blocks on a slow script, with the title after that script.
    ///
    /// The title is deliberately after the script: at commit the parser has not reached it, so a
    /// tool that returns at the commit gives the caller an empty title. This is the state the
    /// Windows lane saw; the 600 ms script keeps it observable for long enough on any host.
    async fn slow_parsing_page() -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the page server binds");
        let port = listener
            .local_addr()
            .expect("the page server is bound")
            .port();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    let read = socket.read(&mut buffer).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..read]);
                    let path = request
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (body, content_type) = if path == "/slow.js" {
                        tokio::time::sleep(Duration::from_millis(600)).await;
                        ("/* slow */", "application/javascript")
                    } else {
                        (
                            "<script src=\"/slow.js\"></script><title>SUMMRISE_CDP_SLOW</title>",
                            "text/html",
                        )
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn open_waits_for_a_document_that_is_still_parsing() {
        let _gate = launch_gate().await;
        let Some((_dir, _data, registry)) = fixture("browser-open-parsing") else {
            return;
        };
        let port = slow_parsing_page().await;

        let started = Instant::now();
        let target = registry
            .open(&format!("http://127.0.0.1:{port}/page"))
            .await
            .expect("the page opens");
        let elapsed = started.elapsed();
        let title = registry
            .eval(&target, "document.title")
            .await
            .expect("the title evaluates immediately after open");
        assert_eq!(
            title.value,
            Some(json!("SUMMRISE_CDP_SLOW")),
            "open returns only after the parser has reached the title"
        );
        let state = registry
            .eval(&target, "document.readyState")
            .await
            .expect("readyState evaluates immediately after open");
        assert!(
            matches!(
                state.value.as_ref().and_then(Value::as_str),
                Some("interactive" | "complete")
            ),
            "open waits for the document to finish parsing: {state:?}"
        );
        assert!(
            elapsed >= Duration::from_millis(500),
            "open actually waited for the slow script: {elapsed:?}"
        );

        registry.shutdown().await;
    }

    /// The argument the fake-chrome probe passes; the generated script exits before its body.
    const FAKE_CHROME_PROBE: &str = "--summrise-probe";

    /// An executable shell script standing in for Chrome.
    fn fake_chrome(dir: &TempDir, body: &str) -> PathBuf {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join("fake-chrome");
        // The generated script exits before its body when probed, so the helper can exec it here
        // without running the scenario (writing the counter, sleeping, exiting 7, ...).
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = \"{FAKE_CHROME_PROBE}\" ]; then exit 0; fi\n{body}\n"
        );
        {
            let mut file = fs::File::create(&path).expect("the fake chrome is creatable");
            file.write_all(script.as_bytes())
                .expect("the fake chrome is written");
            file.flush().expect("the fake chrome is flushed");
            file.sync_all().expect("the fake chrome reaches the disk");
            // The handle is dropped here, before anything execs the file. A write handle still
            // open anywhere is what Linux reports as ETXTBSY at exec time.
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .expect("the fake chrome is executable");

        // Even with the handle closed, a loaded runner can still report ETXTBSY (a forked child
        // may have inherited a write handle). Probe the program until the kernel accepts it; the
        // probe argument makes the script exit without its body. A genuinely broken fake (no
        // interpreter, no execute bit) fails here with its own error.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match Command::new(&path).arg(FAKE_CHROME_PROBE).status() {
                Ok(_) => break,
                Err(error) if executable_busy(&error) && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => panic!("the fake chrome cannot be executed: {error}"),
            }
        }
        path
    }

    /// Whether an exec failed because the file still had a write handle (Linux ETXTBSY).
    fn executable_busy(error: &std::io::Error) -> bool {
        error.kind() == std::io::ErrorKind::ExecutableFileBusy || error.raw_os_error() == Some(26)
    }

    #[test]
    fn the_fake_chrome_probe_runs_nothing() {
        let dir = TempDir::new("browser-fake-chrome");
        let marker = dir.join("marker");
        let chrome = fake_chrome(&dir, &format!("echo ran > \"{}\"", marker.display()));
        let status = Command::new(&chrome)
            .arg(FAKE_CHROME_PROBE)
            .status()
            .expect("the fake chrome can be probed");
        assert!(status.success(), "the probe exits 0");
        assert!(
            !marker.exists(),
            "the probe argument must not run the fake chrome's body"
        );
    }

    #[tokio::test]
    async fn a_launch_failure_reports_the_exit_status_and_stderr_tail() {
        let dir = TempDir::new("browser-launch-exit");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let chrome = fake_chrome(&dir, "echo SUMMRISE_EXIT_MARKER >&2\nexit 7");
        let registry = BrowserRegistry::with_chrome(&data, chrome);

        let error = registry
            .list()
            .await
            .expect_err("the fake browser exits before opening a port");
        let message = error.to_string();
        assert!(
            message.contains("exit status: 7"),
            "the exit status is named: {message}"
        );
        assert!(
            message.contains("SUMMRISE_EXIT_MARKER"),
            "the stderr tail is quoted: {message}"
        );
    }

    #[tokio::test]
    async fn a_bind_failure_is_retried_and_stops_after_three_attempts() {
        let dir = TempDir::new("browser-launch-retry");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let counter = dir.join("attempts");
        let chrome = fake_chrome(
            &dir,
            &format!(
                "echo 'bind() failed: Address already in use' >&2\necho attempt >> \"{}\"\nexit 1",
                counter.display()
            ),
        );
        let registry = BrowserRegistry::with_chrome(&data, chrome);

        let error = registry
            .list()
            .await
            .expect_err("a port that cannot be bound is a launch failure");
        let message = error.to_string();
        let attempts = fs::read_to_string(&counter)
            .unwrap_or_default()
            .lines()
            .count();
        assert_eq!(
            attempts, 3,
            "a bind failure is retried up to three attempts: {message}"
        );
        assert!(message.contains("exit status: 1"), "{message}");
        assert!(message.contains("bind() failed"), "{message}");
    }

    #[test]
    fn the_retry_decision_retries_only_a_bind_failure() {
        assert_eq!(
            next_action(LaunchOutcome::BindFailure, 1),
            LaunchAction::Retry(2)
        );
        assert_eq!(
            next_action(LaunchOutcome::BindFailure, 2),
            LaunchAction::Retry(3)
        );
        assert_eq!(
            next_action(LaunchOutcome::BindFailure, MAX_LAUNCH_ATTEMPTS),
            LaunchAction::Fail,
            "the third attempt is the last"
        );
        for outcome in [
            LaunchOutcome::Timeout,
            LaunchOutcome::Exited,
            LaunchOutcome::Malformed,
            LaunchOutcome::Other,
        ] {
            assert_eq!(
                next_action(outcome, 1),
                LaunchAction::Fail,
                "{outcome:?} is not worth another port"
            );
        }
    }

    #[test]
    fn a_bind_failure_is_recognised_from_chrome_stderr() {
        for stderr in [
            "[1:2:ERROR:socket_win.cc(56)] bind() failed: Only one usage of each socket address \
             (protocol/network address/port) is normally permitted. (10048)",
            "socket_posix.cc: bind() failed: Address already in use (98)",
            "Cannot start http server for devtools.",
        ] {
            assert!(looks_like_bind_failure(stderr), "{stderr}");
        }
        assert!(!looks_like_bind_failure(
            "GPU process isn't usable. Goodbye."
        ));
    }

    #[tokio::test]
    async fn a_launch_probe_timeout_names_the_port_and_the_live_child() {
        let dir = TempDir::new("browser-probe-timeout");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let chrome = fake_chrome(&dir, "echo SUMMRISE_PROBE_MARKER >&2\nsleep 30");
        let registry = BrowserRegistry::with_chrome_timeout(&data, chrome, 1_000);

        let started = Instant::now();
        let error = registry
            .list()
            .await
            .expect_err("a browser that never answers is a launch failure");
        let elapsed = started.elapsed();
        let message = error.to_string();

        assert!(
            elapsed < Duration::from_secs(5),
            "the configurable readiness bound is used: {elapsed:?}"
        );
        assert!(
            message.contains("chrome is still running"),
            "the timeout says the child is alive: {message}"
        );
        assert!(
            message.contains("SUMMRISE_PROBE_MARKER"),
            "the timeout quotes the stderr tail: {message}"
        );
        let port = message.split("127.0.0.1:").nth(1).and_then(|rest| {
            rest.split(|character: char| !character.is_ascii_digit())
                .next()
                .and_then(|digits| digits.parse::<u16>().ok())
        });
        assert!(
            port.is_some_and(|port| port > 1024),
            "the chosen port is named in the failure: {message}"
        );
    }

    #[tokio::test]
    async fn a_launch_sweeps_dead_profiles_and_keeps_a_live_one() {
        let _gate = launch_gate().await;
        use std::os::unix::fs::symlink;

        let Some(chrome) = chrome_or_skip() else {
            return;
        };
        let dir = TempDir::new("browser-sweep");
        let data = dir.join("data");
        let profiles = data.join("chrome-profile");
        fs::create_dir_all(&profiles).expect("the profile root is creatable");

        // A lock naming a pid that cannot exist: the device was killed and this profile is dead.
        let stale = profiles.join("run-stale");
        fs::create_dir_all(&stale).expect("the stale profile is creatable");
        symlink("host-999999999", stale.join("SingletonLock"))
            .expect("the stale lock is creatable");

        // No lock, but a day old: a failed launch's leftover.
        let old = profiles.join("run-old");
        fs::create_dir_all(&old).expect("the old profile is creatable");
        fs::File::open(&old)
            .expect("the old profile opens")
            .set_modified(SystemTime::now() - Duration::from_secs(25 * 60 * 60))
            .expect("the old profile's mtime is settable");

        // A lock naming this live test process: never swept, whoever owns it.
        let live = profiles.join("run-live");
        fs::create_dir_all(&live).expect("the live profile is creatable");
        symlink(
            format!("host-{}", std::process::id()),
            live.join("SingletonLock"),
        )
        .expect("the live lock is creatable");

        let registry = BrowserRegistry::with_chrome(&data, chrome);
        registry.list().await.expect("the browser starts");

        assert!(!stale.exists(), "a stale lock is swept");
        assert!(!old.exists(), "a profile older than a day is swept");
        assert!(
            live.exists(),
            "a profile whose lock names a live process is kept"
        );
        let directories: Vec<String> = fs::read_dir(&profiles)
            .expect("the profile root reads")
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            directories.len(),
            2,
            "only the live profile and this launch's remain: {directories:?}"
        );

        registry.shutdown().await;
        assert!(
            live.exists(),
            "shutdown touches only the profile it created"
        );
        assert_eq!(
            fs::read_dir(&profiles)
                .expect("the profile root reads")
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .count(),
            1,
            "this launch's profile is gone and the live one is untouched"
        );
    }

    #[tokio::test]
    async fn a_missing_chrome_binary_is_a_typed_refusal() {
        let dir = TempDir::new("browser-missing-chrome");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let registry =
            BrowserRegistry::with_chrome(&data, PathBuf::from("/nonexistent/summrise-chrome"));

        let error = registry
            .list()
            .await
            .expect_err("there is no browser to start");

        assert!(matches!(error, BrowserError::Spawn { .. }), "{error:?}");
        assert!(
            error.to_string().contains("cannot start"),
            "the refusal names the failed start: {error}"
        );
    }
    #[test]
    fn certificate_bypass_is_private_only() {
        for url in [
            "https://localhost/",
            "https://127.0.0.1:8443/",
            "https://192.168.1.1/",
            "https://10.2.3.4/",
            "https://172.16.0.1/",
            "https://169.254.10.1/",
            "https://router.local/",
            "https://[::1]/",
            "http://192.168.0.1/",
        ] {
            assert!(Browser::cert_bypass_allowed(url), "{url} is private");
        }
        for url in [
            "https://example.com/",
            "https://192.168.1.1.evil.com/",
            "https://172.15.0.1/",
            "https://172.32.0.1/",
            "https://8.8.8.8/",
            "ftp://192.168.1.1/",
            "file:///etc/passwd",
            "https://",
        ] {
            assert!(!Browser::cert_bypass_allowed(url), "{url} must validate");
        }
    }
}
