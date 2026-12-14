//! The values: grant coverage and the signed-grant conversion.

use super::*;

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
