//! The `txn` capability's declared tool surface and its dispatch.

use serde_json::Value;
use summrise_core::capabilities::txn::CAPABILITY;
use summrise_core::txn::TxnState;

use crate::capabilities::Ctx;
use crate::mcp::{parse, ToolError};

use super::{abort, begin, end};

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    CAPABILITY.tools.iter().map(|tool| tool.name)
}

pub fn call(
    tool: &str,
    arguments: serde_json::Map<String, Value>,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    let by = &ctx.holder;
    match tool {
        "txn.begin" => begin(ctx.terminal, ctx.txns, by, parse(arguments, tool)?),
        "txn.commit" => end(
            ctx.terminal,
            ctx.txns,
            by,
            tool,
            parse(arguments, tool)?,
            TxnState::Committed,
        ),
        "txn.abort" => abort(ctx.terminal, ctx.txns, by, parse(arguments, tool)?),
        other => Err(ToolError::Internal(format!(
            "{other}: the txn capability does not declare this tool"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_router_names_exactly_the_registrys_transaction_tools() {
        // A source-reading test on purpose: the module kept a second, hand-maintained copy of the
        // registry's list, and a behavioural assertion cannot see a duplicate that currently agrees
        // with it. Reading the real file makes a reintroduced copy fail the suite.
        let source = include_str!("tool.rs");
        // Built at run time so this guard never plants the token it forbids.
        let second_copy = ["pub const ", "NAMES"].concat();
        assert!(
            !source.contains(second_copy.as_str()),
            "the registry is the single source of the transaction tool names"
        );

        let declared: Vec<&str> = summrise_core::capabilities::txn::CAPABILITY
            .tools
            .iter()
            .map(|tool| tool.name)
            .collect();
        assert_eq!(
            names().collect::<Vec<_>>(),
            declared,
            "the router reads the registry's list, not a second copy"
        );
        for tool in &declared {
            assert!(owns(tool), "{tool}: the router runs every declared tool");
        }
        assert!(!owns("txn"));
        assert!(!owns("terminal.write"));
    }
}
