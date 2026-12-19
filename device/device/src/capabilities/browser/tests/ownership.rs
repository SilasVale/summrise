//! Target ownership tests, moved out of `browser::tests` as a pure move.

use super::fixtures::*;
use super::*;

/// Task-bound visibility and the task-end close sweep need no Chrome: seeded ownership rows
/// prove `browser.list`'s filter matches explicit-target/shutdown attribution (M1), and that a
/// task-end close never launches a browser (no live browser means the page is already gone, so
/// its row is forgotten and the sweep reports it closed rather than starting Chrome).
#[tokio::test]
async fn task_scope_visibility_and_task_end_close_need_no_live_browser() {
    let registry = BrowserRegistry::with_chrome(
        std::path::Path::new("/tmp"),
        std::path::PathBuf::from("/nonexistent-summrise-chrome"),
    );
    let task_a = TaskId::parse("task-0123456789abcdef-abcdef-1").expect("task id");
    let task_b = TaskId::parse("task-0123456789abcdef-abcdef-2").expect("task id");
    registry.test_seed_owner("page-a", Holder::install(), Some(task_a.clone()), None);
    registry.test_seed_owner("page-b", Holder::install(), Some(task_b.clone()), None);
    registry.test_seed_owner("page-panel", Holder::panel(), Some(task_a.clone()), None);
    registry.test_seed_owner("page-machine", Holder::install(), None, None);
    let owner = Holder::install();
    let scope_a = TargetScope {
        holder: Some(&owner),
        task: Some(&task_a),
        session: None,
    };
    assert!(registry.scope_allows_target(&scope_a, "page-a"));
    assert!(!registry.scope_allows_target(&scope_a, "page-b"));
    assert!(!registry.scope_allows_target(&scope_a, "page-panel"));
    assert!(
        registry.scope_allows_target(&scope_a, "page-machine"),
        "a task-bound Owner-side door still sees Machine/legacy work it may reach explicitly \
         (browser.shutdown separately refuses destroying it: M1)"
    );
    let scope_without_task = TargetScope {
        holder: Some(&owner),
        task: None,
        session: None,
    };
    assert!(!registry.scope_allows_target(&scope_without_task, "page-a"));
    assert!(registry.scope_allows_target(&scope_without_task, "page-machine"));
    let panel = Holder::panel();
    let panel_scope = TargetScope {
        holder: Some(&panel),
        task: None,
        session: None,
    };
    assert!(registry.scope_allows_target(&panel_scope, "page-a"));
    assert!(registry.scope_allows_target(&panel_scope, "page-b"));
    assert!(registry.scope_allows_target(&panel_scope, "page-panel"));
    assert!(registry.scope_allows_target(&panel_scope, "page-machine"));

    // No browser is live: the sweep reports the page gone and forgets its row, never launching
    // Chrome (with an intentionally nonexistent executable a launch would fail).
    assert_eq!(
        registry
            .close_for_task_end("page-a")
            .await
            .expect("an absent browser is already closed"),
        false
    );
    assert!(
        registry.owner_of("page-a").is_none(),
        "a gone page's ownership row is forgotten"
    );
    assert!(registry.owner_of("page-b").is_some());
    assert!(registry.owner_of("page-machine").is_some());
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
