//! Target ownership tests, moved out of `browser::tests` as a pure move.

use super::fixtures::*;
use super::*;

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
