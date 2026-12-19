//! Registry launch-mode tests, moved out of `browser::tests` as a pure move.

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
        .insert(
            "target-a".to_owned(),
            TargetOwner {
                holder: Holder::panel(),
                task: None,
                session: Some("session-a".to_owned()),
            },
        );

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
