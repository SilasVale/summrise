use super::*;

#[test]
fn next_action_allows_three_restarts_and_then_gives_up() {
    assert_eq!(next_action(0, false), Action::Start);
    assert_eq!(next_action(0, true), Action::RetryAfterMs(1_000));
    assert_eq!(next_action(1, true), Action::RetryAfterMs(2_000));
    assert_eq!(next_action(2, true), Action::RetryAfterMs(4_000));
    assert_eq!(next_action(3, true), Action::GiveUp);
    assert_eq!(
        next_action(u8::MAX, true),
        Action::GiveUp,
        "the guard must not wrap or index past the table"
    );
}

#[test]
fn the_restart_budget_gives_up_on_consecutive_failures() {
    let mut budget = RestartBudget::new();
    assert_eq!(
        budget.on_child_exit(Duration::from_secs(1)),
        Action::RetryAfterMs(1_000)
    );
    assert_eq!(budget.attempts(), 1);
    assert_eq!(
        budget.on_child_exit(Duration::from_secs(1)),
        Action::RetryAfterMs(2_000)
    );
    assert_eq!(budget.attempts(), 2);
    assert_eq!(
        budget.on_child_exit(Duration::from_secs(1)),
        Action::RetryAfterMs(4_000)
    );
    assert_eq!(budget.attempts(), 3);
    assert_eq!(budget.on_child_exit(Duration::from_secs(1)), Action::GiveUp);
    assert_eq!(budget.attempts(), 3);
}

#[test]
fn the_restart_budget_resets_after_a_stable_child() {
    let mut budget = RestartBudget::new();
    for _ in 0..MAX_RESTARTS {
        assert!(matches!(
            budget.on_child_exit(Duration::from_secs(1)),
            Action::RetryAfterMs(_)
        ));
    }
    assert_eq!(budget.attempts(), 3);
    // The next child lived long enough that its exit starts a new sequence, not give-up.
    assert_eq!(
        budget.on_child_exit(Duration::from_millis(STABLE_AFTER_MS)),
        Action::RetryAfterMs(1_000)
    );
    assert_eq!(budget.attempts(), 1, "a stable life resets the sequence");
    // And a second stable child does it again.
    assert_eq!(
        budget.on_child_exit(Duration::from_secs(120)),
        Action::RetryAfterMs(1_000)
    );
    assert_eq!(budget.attempts(), 1);
}

#[test]
fn the_restart_budget_is_not_reset_one_millisecond_before_stable() {
    let mut budget = RestartBudget::new();
    for _ in 0..MAX_RESTARTS {
        budget.on_child_exit(Duration::from_secs(1));
    }
    assert_eq!(
        budget.on_child_exit(Duration::from_millis(STABLE_AFTER_MS - 1)),
        Action::GiveUp
    );
}
