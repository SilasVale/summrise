use super::*;

const TIMEOUT_MS: u64 = 500;
const STABLE_WINDOW_MS: u64 = 60_000;
const START_AT: u64 = 1_000;

fn new_path() -> Path {
    Path::new(TIMEOUT_MS, STABLE_WINDOW_MS)
}

fn in_rendezvous() -> Path {
    let mut path = new_path();
    assert_eq!(
        path.apply(PathEvent::Start, START_AT),
        vec![PathAction::RequestRendezvous]
    );
    path
}

fn in_punching() -> Path {
    let mut path = in_rendezvous();
    assert_eq!(
        path.apply(PathEvent::Candidates { fresh: true }, 2_000),
        vec![PathAction::StartPunch { deadline_ms: 2_500 }]
    );
    path
}

fn in_direct() -> Path {
    let mut path = in_punching();
    assert_eq!(
        path.apply(PathEvent::PunchOpen, 3_000),
        vec![PathAction::UseDirect]
    );
    path
}

fn in_relayed() -> Path {
    let mut path = in_punching();
    assert_eq!(
        path.apply(PathEvent::PunchFailed, 3_000),
        vec![PathAction::UseRelay {
            reason: RelayReason::PunchFailed
        }]
    );
    path
}

fn punch_again(path: &mut Path, now_ms: u64) {
    assert_eq!(
        path.apply(PathEvent::Candidates { fresh: true }, now_ms),
        vec![PathAction::StartPunch {
            deadline_ms: now_ms + TIMEOUT_MS
        }]
    );
    assert_eq!(
        path.apply(PathEvent::PunchOpen, now_ms),
        vec![PathAction::UseDirect]
    );
}

fn in_closed() -> Path {
    let mut path = in_direct();
    let mut now_ms = 10_000;
    for _ in 0..5 {
        assert!(matches!(
            path.apply(PathEvent::DirectClosed, now_ms).as_slice(),
            [PathAction::Retry { .. }]
        ));
        punch_again(&mut path, now_ms);
        now_ms += 1_000;
    }
    assert_eq!(
        path.apply(PathEvent::DirectClosed, now_ms),
        vec![PathAction::GiveUp {
            reason: GiveUpReason::AttemptsExhausted,
            attempt: 6,
        }]
    );
    assert_eq!(path.state(), PathState::Closed);
    path
}

#[derive(Clone, Copy, Debug)]
enum Place {
    Idle,
    Rendezvous,
    Punching,
    Direct,
    Relayed,
}

impl Place {
    fn state(self) -> PathState {
        match self {
            Place::Idle => PathState::Idle,
            Place::Rendezvous => PathState::Rendezvous,
            Place::Punching => PathState::Punching,
            Place::Direct => PathState::Direct,
            Place::Relayed => PathState::Relayed,
        }
    }
}

fn at(place: Place) -> Path {
    match place {
        Place::Idle => new_path(),
        Place::Rendezvous => in_rendezvous(),
        Place::Punching => in_punching(),
        Place::Direct => in_direct(),
        Place::Relayed => in_relayed(),
    }
}

#[test]
fn a_new_path_is_idle_and_ignores_a_tick() {
    let mut path = new_path();
    assert_eq!(path.state(), PathState::Idle);
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 10_000 }, 10_000),
        Vec::new()
    );
    assert_eq!(path.state(), PathState::Idle);
}

#[test]
fn start_moves_idle_to_rendezvous_and_asks_for_one() {
    let mut path = new_path();
    assert_eq!(
        path.apply(PathEvent::Start, START_AT),
        vec![PathAction::RequestRendezvous]
    );
    assert_eq!(path.state(), PathState::Rendezvous);
}

#[test]
fn a_start_while_rendezvousing_restarts_the_timer() {
    let mut path = in_rendezvous();
    assert_eq!(
        path.apply(PathEvent::Start, 1_400),
        vec![PathAction::RequestRendezvous]
    );
    assert_eq!(path.state(), PathState::Rendezvous);
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 1_899 }, 1_899),
        Vec::new()
    );
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 1_900 }, 1_900),
        vec![PathAction::UseRelay {
            reason: RelayReason::RendezvousTimeout
        }]
    );
}

#[test]
fn fresh_candidates_start_a_punch_at_the_deadline() {
    let mut path = in_rendezvous();
    assert_eq!(
        path.apply(PathEvent::Candidates { fresh: true }, 2_000),
        vec![PathAction::StartPunch { deadline_ms: 2_500 }]
    );
    assert_eq!(path.state(), PathState::Punching);
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 2_499 }, 2_499),
        Vec::new()
    );
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 2_500 }, 2_500),
        vec![PathAction::UseRelay {
            reason: RelayReason::PunchTimeout
        }]
    );
}

#[test]
fn stale_candidates_retry_without_leaving_rendezvous() {
    let mut path = in_rendezvous();
    assert_eq!(
        path.apply(PathEvent::Candidates { fresh: false }, 1_200),
        vec![PathAction::Retry {
            after_ms: 1_000,
            attempt: 0,
        }]
    );
    assert_eq!(path.state(), PathState::Rendezvous);
}

#[test]
fn a_stale_candidate_retry_carries_the_attempt_count() {
    let mut path = in_direct();
    assert_eq!(
        path.apply(PathEvent::DirectClosed, 10_000),
        vec![PathAction::Retry {
            after_ms: 1_000,
            attempt: 1,
        }]
    );
    punch_again(&mut path, 10_000);
    assert_eq!(
        path.apply(PathEvent::DirectClosed, 11_000),
        vec![PathAction::Retry {
            after_ms: 2_000,
            attempt: 2,
        }]
    );
    assert_eq!(path.state(), PathState::Rendezvous);
    assert_eq!(
        path.apply(PathEvent::Candidates { fresh: false }, 11_100),
        vec![PathAction::Retry {
            after_ms: 2_000,
            attempt: 2,
        }]
    );
}

#[test]
fn punch_open_takes_the_direct_path() {
    let mut path = in_punching();
    assert_eq!(
        path.apply(PathEvent::PunchOpen, 3_000),
        vec![PathAction::UseDirect]
    );
    assert_eq!(path.state(), PathState::Direct);
}

#[test]
fn punch_failure_hands_over_to_the_relay_immediately() {
    let mut path = in_punching();
    assert_eq!(
        path.apply(PathEvent::PunchFailed, 2_001),
        vec![PathAction::UseRelay {
            reason: RelayReason::PunchFailed
        }]
    );
    assert_eq!(path.state(), PathState::Relayed);
}

#[test]
fn a_punch_past_its_deadline_times_out_to_the_relay() {
    let cases: [(u64, Vec<PathAction>, PathState); 3] = [
        (2_499, Vec::new(), PathState::Punching),
        (
            2_500,
            vec![PathAction::UseRelay {
                reason: RelayReason::PunchTimeout,
            }],
            PathState::Relayed,
        ),
        (
            9_000,
            vec![PathAction::UseRelay {
                reason: RelayReason::PunchTimeout,
            }],
            PathState::Relayed,
        ),
    ];

    for (now_ms, actions, state) in cases {
        let mut path = in_punching();
        assert_eq!(
            path.apply(PathEvent::Tick { now_ms }, now_ms),
            actions,
            "tick at {now_ms}"
        );
        assert_eq!(path.state(), state, "tick at {now_ms}");
    }
}

#[test]
fn a_tick_uses_the_instant_in_the_event() {
    let mut path = in_punching();

    // `apply`'s argument is when the event is applied. A Tick names its own instant, and that
    // is the one compared to the deadline — the tick cannot be stale or early behind its name.
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 2_499 }, 90_000),
        Vec::new()
    );
    assert_eq!(path.state(), PathState::Punching);
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 2_500 }, 0),
        vec![PathAction::UseRelay {
            reason: RelayReason::PunchTimeout
        }]
    );
    assert_eq!(path.state(), PathState::Relayed);
}

#[test]
fn a_rendezvous_past_its_deadline_times_out_with_its_own_reason() {
    let mut path = in_rendezvous();
    assert_eq!(
        path.apply(PathEvent::Candidates { fresh: false }, 1_400),
        vec![PathAction::Retry {
            after_ms: 1_000,
            attempt: 0,
        }]
    );
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 1_499 }, 1_499),
        Vec::new()
    );
    assert_eq!(path.state(), PathState::Rendezvous);
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 1_500 }, 1_500),
        vec![PathAction::UseRelay {
            reason: RelayReason::RendezvousTimeout
        }]
    );
    assert_eq!(path.state(), PathState::Relayed);
}

#[test]
fn a_direct_close_retries_with_the_backoff() {
    let mut path = in_direct();
    let expected = [1_000u64, 2_000, 4_000, 8_000, 16_000];
    let mut now_ms = 10_000;

    for (index, delay) in expected.into_iter().enumerate() {
        let attempt = u8::try_from(index + 1).expect("at most five attempts");
        assert_eq!(
            path.apply(PathEvent::DirectClosed, now_ms),
            vec![PathAction::Retry {
                after_ms: delay,
                attempt,
            }],
            "attempt {attempt}"
        );
        assert_eq!(path.state(), PathState::Rendezvous);
        punch_again(&mut path, now_ms);
        now_ms += 1_000;
    }
}

#[test]
fn a_relay_close_is_treated_like_a_direct_close() {
    let mut path = in_relayed();
    assert_eq!(
        path.apply(PathEvent::RelayClosed, 20_000),
        vec![PathAction::Retry {
            after_ms: 1_000,
            attempt: 1,
        }]
    );
    assert_eq!(path.state(), PathState::Rendezvous);

    assert_eq!(
        path.apply(PathEvent::Candidates { fresh: true }, 21_000),
        vec![PathAction::StartPunch {
            deadline_ms: 21_500
        }]
    );
    assert_eq!(
        path.apply(PathEvent::PunchFailed, 21_000),
        vec![PathAction::UseRelay {
            reason: RelayReason::PunchFailed
        }]
    );
    assert_eq!(
        path.apply(PathEvent::RelayClosed, 21_000),
        vec![PathAction::Retry {
            after_ms: 2_000,
            attempt: 2,
        }]
    );
    assert_eq!(path.state(), PathState::Rendezvous);
}

#[test]
fn a_sixth_close_gives_up_and_the_path_closes() {
    let mut path = in_direct();
    let mut now_ms = 10_000;

    for attempt in 1u8..=5 {
        assert_eq!(
            path.apply(PathEvent::DirectClosed, now_ms),
            vec![PathAction::Retry {
                after_ms: backoff(attempt),
                attempt,
            }],
            "attempt {attempt}"
        );
        punch_again(&mut path, now_ms);
        now_ms += 1_000;
    }

    assert_eq!(
        path.apply(PathEvent::DirectClosed, now_ms),
        vec![PathAction::GiveUp {
            reason: GiveUpReason::AttemptsExhausted,
            attempt: 6,
        }]
    );
    assert_eq!(path.state(), PathState::Closed);
}

#[test]
fn a_path_up_for_the_stable_window_starts_the_retries_over() {
    // The path is usable from 3_000 (PunchOpen). Closing at 5_000 is a quick flip: attempt 1.
    let mut path = in_direct();
    assert_eq!(
        path.apply(PathEvent::DirectClosed, 5_000),
        vec![PathAction::Retry {
            after_ms: 1_000,
            attempt: 1,
        }]
    );

    // Up again from 5_000 and closed at 66_000: 61 s of use resets the budget before this close
    // counts, so it is retry 1 rather than retry 2.
    punch_again(&mut path, 5_000);
    assert_eq!(
        path.apply(PathEvent::DirectClosed, 66_000),
        vec![PathAction::Retry {
            after_ms: 1_000,
            attempt: 1,
        }]
    );
    assert_eq!(path.state(), PathState::Rendezvous);
}

#[test]
fn a_path_up_for_less_than_the_stable_window_keeps_counting() {
    let mut path = in_direct();
    assert_eq!(
        path.apply(PathEvent::DirectClosed, 4_000),
        vec![PathAction::Retry {
            after_ms: 1_000,
            attempt: 1,
        }]
    );

    punch_again(&mut path, 4_000);
    // 59_999 ms of use is short of the 60 s window, so this is the second consecutive close.
    assert_eq!(
        path.apply(PathEvent::DirectClosed, 63_999),
        vec![PathAction::Retry {
            after_ms: 2_000,
            attempt: 2,
        }]
    );
}

#[test]
fn the_stable_window_boundary_is_inclusive() {
    let cases = [(STABLE_WINDOW_MS - 1, 2u8), (STABLE_WINDOW_MS, 1)];

    for (up_for_ms, expected_attempt) in cases {
        let mut path = in_direct();
        assert_eq!(
            path.apply(PathEvent::DirectClosed, 4_000),
            vec![PathAction::Retry {
                after_ms: 1_000,
                attempt: 1,
            }]
        );
        punch_again(&mut path, 4_000);
        assert_eq!(
            path.apply(PathEvent::DirectClosed, 4_000 + up_for_ms),
            vec![PathAction::Retry {
                after_ms: backoff(expected_attempt),
                attempt: expected_attempt,
            }],
            "up for {up_for_ms} ms"
        );
    }
}

#[test]
fn a_rendezvous_timeout_does_not_make_the_relay_stable() {
    let mut path = in_direct();
    assert_eq!(
        path.apply(PathEvent::DirectClosed, 5_000),
        vec![PathAction::Retry {
            after_ms: 1_000,
            attempt: 1,
        }]
    );

    // The retry never finds a peer: the rendezvous times out into the relay. No path was ever
    // usable, so a later relay close is not evidence of stability and must not reset the count.
    assert_eq!(
        path.apply(PathEvent::Start, 10_000),
        vec![PathAction::RequestRendezvous]
    );
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 10_500 }, 10_500),
        vec![PathAction::UseRelay {
            reason: RelayReason::RendezvousTimeout
        }]
    );
    assert_eq!(path.state(), PathState::Relayed);

    assert_eq!(
        path.apply(PathEvent::RelayClosed, 80_000),
        vec![PathAction::Retry {
            after_ms: 2_000,
            attempt: 2,
        }]
    );
}

#[test]
fn a_relay_that_never_opens_keeps_counting() {
    let mut path = in_relayed();
    assert_eq!(
        path.apply(PathEvent::RelayClosed, 4_000),
        vec![PathAction::Retry {
            after_ms: 1_000,
            attempt: 1,
        }]
    );

    // Back through the rendezvous and a punch that times out: the relay is ordered, but the
    // channel never opens. A close sixty seconds later is a second consecutive failure, not a
    // stable path, because no path ever carried a frame.
    assert_eq!(
        path.apply(PathEvent::Start, 4_000),
        vec![PathAction::RequestRendezvous]
    );
    assert_eq!(
        path.apply(PathEvent::Candidates { fresh: true }, 4_100),
        vec![PathAction::StartPunch { deadline_ms: 4_600 }]
    );
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 4_600 }, 4_600),
        vec![PathAction::UseRelay {
            reason: RelayReason::PunchTimeout
        }]
    );
    assert_eq!(
        path.apply(PathEvent::RelayClosed, 65_600),
        vec![PathAction::Retry {
            after_ms: 2_000,
            attempt: 2,
        }],
        "the order to use the relay is not an open; the budget must count this failure"
    );
    assert_eq!(path.state(), PathState::Rendezvous);
}

#[test]
fn a_relay_stable_window_runs_from_the_open_event() {
    let mut path = in_relayed();
    assert_eq!(
        path.apply(PathEvent::RelayClosed, 4_000),
        vec![PathAction::Retry {
            after_ms: 1_000,
            attempt: 1,
        }]
    );
    assert_eq!(
        path.apply(PathEvent::Start, 4_000),
        vec![PathAction::RequestRendezvous]
    );
    assert_eq!(
        path.apply(PathEvent::Candidates { fresh: true }, 4_100),
        vec![PathAction::StartPunch { deadline_ms: 4_600 }]
    );
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 4_600 }, 4_600),
        vec![PathAction::UseRelay {
            reason: RelayReason::PunchTimeout
        }]
    );
    // THE RELAY OPENS at 4_700: the stable window is measured from HERE, not from 4_600.
    assert_eq!(path.apply(PathEvent::RelayOpen, 4_700), Vec::new());
    assert_eq!(
        path.apply(PathEvent::RelayClosed, 65_700),
        vec![PathAction::Retry {
            after_ms: 1_000,
            attempt: 1,
        }],
        "sixty-one seconds of an OPEN relay reset the budget before this close counts"
    );
}

#[test]
fn a_retry_runs_no_timer_until_the_rendezvous_is_restarted() {
    let mut path = in_direct();
    assert_eq!(
        path.apply(PathEvent::DirectClosed, 10_000),
        vec![PathAction::Retry {
            after_ms: 1_000,
            attempt: 1,
        }]
    );
    assert_eq!(path.state(), PathState::Rendezvous);

    // The backoff is the caller's wait: a tick during it must not burn the rendezvous budget.
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 99_000 }, 99_000),
        Vec::new()
    );
    assert_eq!(path.state(), PathState::Rendezvous);

    assert_eq!(
        path.apply(PathEvent::Start, 100_000),
        vec![PathAction::RequestRendezvous]
    );
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 100_499 }, 100_499),
        Vec::new()
    );
    assert_eq!(
        path.apply(PathEvent::Tick { now_ms: 100_500 }, 100_500),
        vec![PathAction::UseRelay {
            reason: RelayReason::RendezvousTimeout
        }]
    );
    assert_eq!(path.state(), PathState::Relayed);
}

#[test]
fn a_closed_path_does_not_resurrect() {
    let mut path = in_closed();
    assert_eq!(path.state(), PathState::Closed);

    let events = [
        PathEvent::Start,
        PathEvent::Candidates { fresh: true },
        PathEvent::Candidates { fresh: false },
        PathEvent::PunchOpen,
        PathEvent::PunchFailed,
        PathEvent::DirectClosed,
        PathEvent::RelayClosed,
        PathEvent::Tick { now_ms: u64::MAX },
    ];

    for event in events {
        assert_eq!(
            path.apply(event, u64::MAX),
            Vec::new(),
            "{event:?} on a closed path"
        );
        assert_eq!(path.state(), PathState::Closed, "{event:?}");
    }
}

#[test]
fn a_tick_before_the_deadline_changes_nothing() {
    let cases = [(Place::Rendezvous, 1_499u64), (Place::Punching, 2_499)];

    for (place, now_ms) in cases {
        let mut path = at(place);
        assert_eq!(
            path.apply(PathEvent::Tick { now_ms }, now_ms),
            Vec::new(),
            "{place:?} ticked early"
        );
        assert_eq!(path.state(), place.state(), "{place:?} ticked early");
    }
}

#[test]
fn a_settled_path_ignores_ticks() {
    for place in [Place::Direct, Place::Relayed] {
        let mut path = at(place);
        assert_eq!(
            path.apply(PathEvent::Tick { now_ms: u64::MAX }, u64::MAX),
            Vec::new(),
            "{place:?} must not silently fall back"
        );
        assert_eq!(path.state(), place.state(), "{place:?}");
    }
}

#[test]
fn events_outside_their_state_change_nothing() {
    let cases = [
        (Place::Idle, PathEvent::Candidates { fresh: true }),
        (Place::Idle, PathEvent::Candidates { fresh: false }),
        (Place::Idle, PathEvent::PunchOpen),
        (Place::Idle, PathEvent::PunchFailed),
        (Place::Idle, PathEvent::DirectClosed),
        (Place::Idle, PathEvent::RelayClosed),
        (Place::Rendezvous, PathEvent::PunchOpen),
        (Place::Rendezvous, PathEvent::PunchFailed),
        (Place::Rendezvous, PathEvent::DirectClosed),
        (Place::Rendezvous, PathEvent::RelayClosed),
        (Place::Punching, PathEvent::Start),
        (Place::Punching, PathEvent::Candidates { fresh: true }),
        (Place::Punching, PathEvent::Candidates { fresh: false }),
        (Place::Punching, PathEvent::DirectClosed),
        (Place::Punching, PathEvent::RelayClosed),
        (Place::Direct, PathEvent::Start),
        (Place::Direct, PathEvent::Candidates { fresh: true }),
        (Place::Direct, PathEvent::Candidates { fresh: false }),
        (Place::Direct, PathEvent::PunchOpen),
        (Place::Direct, PathEvent::PunchFailed),
        (Place::Direct, PathEvent::RelayClosed),
        (Place::Relayed, PathEvent::Start),
        (Place::Relayed, PathEvent::Candidates { fresh: true }),
        (Place::Relayed, PathEvent::Candidates { fresh: false }),
        (Place::Relayed, PathEvent::PunchOpen),
        (Place::Relayed, PathEvent::PunchFailed),
        (Place::Relayed, PathEvent::DirectClosed),
    ];

    for (place, event) in cases {
        let mut path = at(place);
        assert_eq!(
            path.apply(event, 90_000),
            Vec::new(),
            "{place:?} must ignore {event:?}"
        );
        assert_eq!(
            path.state(),
            place.state(),
            "{place:?} must stay put after {event:?}"
        );
    }
}

#[test]
fn backoff_doubles_from_one_second_to_the_cap() {
    let cases = [
        (0u8, 1_000u64),
        (1, 1_000),
        (2, 2_000),
        (3, 4_000),
        (4, 8_000),
        (5, 16_000),
        (6, 32_000),
        (7, 60_000),
        (8, 60_000),
        (u8::MAX, 60_000),
    ];

    for (attempt, expected) in cases {
        assert_eq!(backoff(attempt), expected, "attempt {attempt}");
    }
}

#[test]
fn backoff_never_decreases() {
    let mut previous = 0;
    for attempt in 0..=u8::MAX {
        let delay = backoff(attempt);
        assert!(
            delay >= previous,
            "attempt {attempt}: {delay} ms is below the previous {previous} ms"
        );
        assert!(
            delay <= 60_000,
            "attempt {attempt}: {delay} ms is above the cap"
        );
        previous = delay;
    }
}

#[test]
fn the_machine_takes_its_clock_as_an_argument() {
    const SOURCE: &str = include_str!("../mesh.rs");
    for forbidden in [concat!("In", "stant"), concat!("System", "Time")] {
        assert!(
            !SOURCE.contains(forbidden),
            "the path state machine takes now_ms; it must not read {forbidden} from the clock"
        );
    }
}
