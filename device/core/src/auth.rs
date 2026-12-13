//! The control contract: one function decides whether a caller may use a tool (design §4.3).
//!
//! The four rules in [`authorize`] are the whole security model. Nothing else in the device checks
//! an origin, a scope or an approval: the panel, the console and MCP render the [`Decision`] this
//! module returns, so `Allow`, `Ask` and `Deny` mean the same thing on every surface.
//!
//! The module is pure on purpose. Time is an input ([`Ctx::now_ms`]) rather than a call to the
//! clock, which is what makes a grant's expiry testable at its exact boundary.

mod authorize;
pub use self::authorize::authorize;

mod decision;
pub use self::decision::{Decision, DenyReason};

mod types;
pub use self::types::{ApprovalState, Ctx, Grant, Subject, ToolCall, Transport};

/// Whether `pattern` matches `name`, with `*` as the only special byte.
///
/// A linear backtracking matcher: it allocates nothing and cannot blow up on a pathological pattern
/// the way a recursive one can. `*` matches any run of bytes, including the empty one, so
/// `terminal.*` covers both `terminal.create` and `terminal.`.
pub fn pattern_matches(pattern: &str, name: &str) -> bool {
    let pattern = pattern.as_bytes();
    let name = name.as_bytes();
    let mut p = 0;
    let mut n = 0;
    let mut star = None;
    let mut resumed = 0;

    while n < name.len() {
        if p < pattern.len() && pattern[p] == b'*' {
            star = Some(p);
            resumed = n;
            p += 1;
        } else if p < pattern.len() && pattern[p] == name[n] {
            p += 1;
            n += 1;
        } else if let Some(star_at) = star {
            p = star_at + 1;
            resumed += 1;
            n = resumed;
        } else {
            return false;
        }
    }

    pattern[p..].iter().all(|byte| *byte == b'*')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grant that covers every tool, live at the `now_ms` the tests use.
    fn live(auto_for_destructive: bool) -> Grant {
        Grant {
            tool_patterns: vec!["*".to_owned()],
            expires_at_ms: 2_000,
            auto_for_destructive,
        }
    }

    fn key() -> Subject {
        Subject::Key {
            id: "key-1".to_owned(),
            scopes: vec!["terminal.*".to_owned()],
        }
    }

    fn tool(name: &str, destructive: bool) -> ToolCall {
        ToolCall {
            name: name.to_owned(),
            destructive,
        }
    }

    fn ctx<'a>(
        subject: Subject,
        grant: Option<&'a Grant>,
        transport: Transport,
        approval: ApprovalState,
        now_ms: i64,
    ) -> Ctx<'a> {
        Ctx {
            subject,
            grant,
            transport,
            approval,
            now_ms,
        }
    }

    fn deny(reason: DenyReason) -> Decision {
        Decision::Deny { reason }
    }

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
    fn a_grant_covers_only_the_tools_its_patterns_match() {
        let grant = Grant {
            tool_patterns: vec![
                "terminal.*".to_owned(),
                "files.read".to_owned(),
                "memory".to_owned(),
            ],
            expires_at_ms: 2_000,
            auto_for_destructive: false,
        };

        let cases = [
            ("terminal.create", true),
            ("terminal.ssh", true),
            ("terminal.serial", true),
            ("terminal.", true),
            ("files.read", true),
            ("memory", true),
            ("files.write", false),
            ("files.read.all", false),
            ("terminalx.pty", false),
            ("Memory", false),
        ];

        for (name, covered) in cases {
            let context = ctx(
                key(),
                Some(&grant),
                Transport::Relay,
                ApprovalState::NotRequired,
                1_000,
            );
            let decision = authorize(&context, &tool(name, false));
            if covered {
                assert_eq!(decision, Decision::Allow, "{name} is covered");
            } else {
                assert_eq!(
                    decision,
                    deny(DenyReason::ToolNotCovered {
                        tool: name.to_owned()
                    }),
                    "{name} is not covered"
                );
            }
        }
    }

    #[test]
    fn a_grant_with_no_patterns_covers_nothing() {
        let grant = Grant {
            tool_patterns: Vec::new(),
            expires_at_ms: 2_000,
            auto_for_destructive: true,
        };
        let context = ctx(
            key(),
            Some(&grant),
            Transport::Loopback,
            ApprovalState::Granted { at_ms: 1_500 },
            1_000,
        );

        assert_eq!(
            authorize(&context, &tool("terminal.create", true)),
            deny(DenyReason::ToolNotCovered {
                tool: "terminal.create".to_owned()
            }),
            "an empty pattern list covers no tool, not every tool"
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
    fn a_signed_console_grant_becomes_a_policy_grant_carrying_its_destructive_consent() {
        let signed = crate::grant::Grant {
            device_id: "ab".repeat(32),
            tools: vec!["files.read".to_owned()],
            expires_at_ms: u64::MAX,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch: 0,
        };

        let policy = Grant::from(&signed);

        assert_eq!(policy.tool_patterns, signed.tools);
        assert_eq!(
            policy.expires_at_ms,
            i64::MAX,
            "an expiry beyond the decision's clock is clamped, never wrapped negative"
        );
        assert!(
            !policy.auto_for_destructive,
            "a grant that did not consent does not preauthorize destruction"
        );
        assert!(policy.covers(&tool("files.read", false)));
        assert!(!policy.covers(&tool("files.write", true)));

        let consenting = crate::grant::Grant {
            allow_destructive: true,
            ..signed
        };
        assert!(
            Grant::from(&consenting).auto_for_destructive,
            "the signature's consent is the policy's standing answer"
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
}
