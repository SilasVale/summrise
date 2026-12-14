//! The authorization tests, one file per cluster.

use super::*;

/// A grant that covers every tool, live at the `now_ms` the tests use.
mod authorize;
mod types;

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
