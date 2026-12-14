//! The four rules, in order, and their refusals.

use super::*;

#[test]
fn the_owner_is_allowed_before_every_other_rule() {
    let expired = Grant {
        tool_patterns: Vec::new(),
        expires_at_ms: 10,
        auto_for_destructive: false,
    };
    let grant = live(false);

    let cases = [
        (
            "no grant over the relay",
            Transport::Relay,
            None,
            ApprovalState::NotRequired,
        ),
        (
            "an expired grant over the console",
            Transport::Console,
            Some(&expired),
            ApprovalState::NotRequired,
        ),
        (
            "a pending approval on loopback",
            Transport::Loopback,
            Some(&grant),
            ApprovalState::Pending,
        ),
    ];

    for (case, transport, presented, approval) in cases {
        for destructive in [false, true] {
            let context = ctx(Subject::Owner, presented, transport, approval, 1_000);
            assert_eq!(
                authorize(&context, &tool("files.write", destructive)),
                Decision::Allow,
                "{case}"
            );
        }
    }
}

#[test]
fn an_anonymous_caller_is_always_denied() {
    let auto = live(true);
    let cases = [
        ("loopback, no grant", Transport::Loopback, None),
        ("relay, an auto grant", Transport::Relay, Some(&auto)),
        (
            "console, an auto grant and an approval",
            Transport::Console,
            Some(&auto),
        ),
    ];

    for (case, transport, presented) in cases {
        for approval in [
            ApprovalState::NotRequired,
            ApprovalState::Pending,
            ApprovalState::Granted { at_ms: 1_500 },
        ] {
            for destructive in [false, true] {
                let context = ctx(Subject::Anonymous, presented, transport, approval, 1_000);
                assert_eq!(
                    authorize(&context, &tool("terminal.create", destructive)),
                    deny(DenyReason::Anonymous),
                    "{case}"
                );
            }
        }
    }
}

#[test]
fn a_remote_call_without_a_grant_is_denied_and_loopback_falls_to_default_deny() {
    let cases = [
        ("relay", Transport::Relay, DenyReason::NoGrant),
        ("console", Transport::Console, DenyReason::NoGrant),
        ("loopback", Transport::Loopback, DenyReason::DefaultDeny),
    ];

    for (case, transport, reason) in cases {
        for destructive in [false, true] {
            let context = ctx(key(), None, transport, ApprovalState::NotRequired, 1_000);
            assert_eq!(
                authorize(&context, &tool("terminal.create", destructive)),
                deny(reason.clone()),
                "{case}"
            );
        }
    }
}

#[test]
fn an_expired_grant_authorizes_nothing() {
    let grant = Grant {
        tool_patterns: vec!["*".to_owned()],
        expires_at_ms: 1_000,
        auto_for_destructive: true,
    };

    // A grant is live strictly before its expiry: at the instant and after it, it is dead. An
    // approval does not revive it, and neither does `auto_for_destructive`.
    for now_ms in [1_000, 1_001, 9_999] {
        let context = ctx(
            key(),
            Some(&grant),
            Transport::Relay,
            ApprovalState::Granted { at_ms: 900 },
            now_ms,
        );
        for destructive in [false, true] {
            assert_eq!(
                authorize(&context, &tool("terminal.create", destructive)),
                deny(DenyReason::GrantExpired {
                    expires_at_ms: 1_000,
                    now_ms,
                }),
                "now_ms = {now_ms}"
            );
        }
    }

    // One millisecond earlier the same grant is live, auto covers the destructive call, and the
    // only thing that changed is the clock.
    let context = ctx(
        key(),
        Some(&grant),
        Transport::Relay,
        ApprovalState::NotRequired,
        999,
    );
    assert_eq!(
        authorize(&context, &tool("terminal.create", true)),
        Decision::Allow
    );
}

#[test]
fn a_live_grant_allows_a_non_destructive_call_on_every_transport() {
    let grant = live(false);

    for transport in [Transport::Loopback, Transport::Relay, Transport::Console] {
        for approval in [
            ApprovalState::NotRequired,
            ApprovalState::Pending,
            ApprovalState::Granted { at_ms: 1_500 },
        ] {
            let context = ctx(key(), Some(&grant), transport, approval, 1_000);
            assert_eq!(
                authorize(&context, &tool("terminal.create", false)),
                Decision::Allow,
                "{transport:?}"
            );
        }
    }
}

#[test]
fn a_destructive_call_asks_when_neither_auto_nor_an_approval_applies() {
    let grant = live(false);

    for approval in [ApprovalState::NotRequired, ApprovalState::Pending] {
        let context = ctx(key(), Some(&grant), Transport::Relay, approval, 1_000);
        assert_eq!(
            authorize(&context, &tool("terminal.create", true)),
            Decision::Ask {
                prompt: "'terminal.create' is destructive and needs approval".to_owned()
            },
            "{approval:?}"
        );
    }
}

#[test]
fn a_destructive_call_is_allowed_when_the_grant_says_auto() {
    let grant = live(true);

    for approval in [ApprovalState::NotRequired, ApprovalState::Pending] {
        let context = ctx(key(), Some(&grant), Transport::Console, approval, 1_000);
        assert_eq!(
            authorize(&context, &tool("terminal.create", true)),
            Decision::Allow,
            "{approval:?}"
        );
    }
}

#[test]
fn a_granted_approval_allows_the_destructive_call() {
    let grant = live(false);
    let context = ctx(
        key(),
        Some(&grant),
        Transport::Relay,
        ApprovalState::Granted { at_ms: 1_500 },
        1_000,
    );

    assert_eq!(
        authorize(&context, &tool("terminal.create", true)),
        Decision::Allow
    );
}

#[test]
fn the_control_plane_is_never_withheld_by_a_tool_list() {
    let none = Grant {
        tool_patterns: Vec::new(),
        expires_at_ms: 2_000,
        auto_for_destructive: false,
    };
    for name in ["txn.begin", "txn.commit", "txn.abort"] {
        assert_eq!(
            authorize(
                &ctx(
                    key(),
                    Some(&none),
                    Transport::Console,
                    ApprovalState::NotRequired,
                    1_000
                ),
                &tool(name, false)
            ),
            Decision::Allow,
            "{name}"
        );
    }
    assert_eq!(
        authorize(
            &ctx(
                key(),
                Some(&none),
                Transport::Console,
                ApprovalState::NotRequired,
                1_000
            ),
            &tool("terminal.create", true)
        ),
        deny(DenyReason::ToolNotCovered {
            tool: "terminal.create".to_owned()
        })
    );
}

#[test]
fn a_narrowed_token_begins_but_reaches_nothing_it_was_not_granted() {
    let narrow = Grant {
        tool_patterns: vec!["files.read".to_owned()],
        expires_at_ms: 2_000,
        auto_for_destructive: false,
    };
    let context = ctx(
        key(),
        Some(&narrow),
        Transport::Console,
        ApprovalState::NotRequired,
        1_000,
    );
    for name in ["txn.begin", "txn.commit", "txn.abort", "files.read"] {
        assert_eq!(
            authorize(&context, &tool(name, false)),
            Decision::Allow,
            "{name}"
        );
    }
    for name in [
        "files.write",
        "state.get",
        "terminal.list",
        "terminal.create",
        "runs.exec",
    ] {
        assert_eq!(
            authorize(&context, &tool(name, true)),
            deny(DenyReason::ToolNotCovered {
                tool: name.to_owned()
            }),
            "{name} is not the control plane"
        );
    }
}

#[test]
fn an_expired_token_cannot_begin_a_transaction() {
    let dead = Grant {
        tool_patterns: Vec::new(),
        expires_at_ms: 1_000,
        auto_for_destructive: true,
    };
    for name in ["txn.begin", "txn.commit"] {
        assert_eq!(
            authorize(
                &ctx(
                    key(),
                    Some(&dead),
                    Transport::Relay,
                    ApprovalState::Granted { at_ms: 900 },
                    1_000
                ),
                &tool(name, false)
            ),
            deny(DenyReason::GrantExpired {
                expires_at_ms: 1_000,
                now_ms: 1_000
            }),
            "{name}"
        );
    }
}

#[test]
fn an_anonymous_caller_cannot_begin_a_transaction() {
    let live = live(true);
    assert_eq!(
        authorize(
            &ctx(
                Subject::Anonymous,
                Some(&live),
                Transport::Console,
                ApprovalState::NotRequired,
                1_000
            ),
            &tool("txn.begin", false)
        ),
        deny(DenyReason::Anonymous)
    );
}
