//! The tool table and its queries: the tool and capability declarations, the one table, the
//! guide text a model reads, and the two lookups the decision and the catalogue make.
//!
//! Split from `registry.rs` (second cut). `super::*` brings the parent imports.

use super::*;

/// One tool a capability exposes, and the facts the decision and the catalogue read.
///
/// No `PartialEq`: the schema field is a function pointer, and comparing two functions is not a
/// question with a meaningful answer.
#[derive(Clone, Copy, Debug)]
pub struct ToolDef {
    /// The wire name a client calls, e.g. `files.read`.
    pub name: &'static str,
    /// Whether calling it does something a later read cannot undo.
    pub destructive: bool,
    /// One sentence a client shows a human; the MCP tool description is this string.
    pub description: &'static str,
    /// The input schema, declared beside the tool. `None` is a capability that has not migrated to
    /// the declaration module yet; the surface falls back to its own table, and a test counts them.
    pub schema: Option<fn() -> Value>,
}

/// One capability: a name, the tools it declares, and its manual entry.
#[derive(Clone, Copy, Debug)]
pub struct Capability {
    /// The capability's own name, e.g. `files`. Every tool name is namespaced by it.
    pub name: &'static str,
    /// The tools the capability declares. The registry is the union of these lists.
    pub tools: &'static [ToolDef],
    /// The manual entry, rendered by [`guide`]; empty until the capability migrates.
    pub guide: &'static str,
}

/// Every capability this device offers.
///
/// The order is the order a client sees in `tools/list`; it is data, so reordering it is a wire
/// change rather than a refactor.
pub const CAPABILITIES: &[Capability] = &[
    crate::capabilities::files::CAPABILITY,
    crate::capabilities::memory::CAPABILITY,
    crate::capabilities::records::CAPABILITY,
    crate::capabilities::loops::CAPABILITY,
    crate::capabilities::terminal::CAPABILITY,
    crate::capabilities::browser::CAPABILITY,
    crate::capabilities::monitor::CAPABILITY,
    crate::capabilities::runs::CAPABILITY,
    crate::capabilities::system::CAPABILITY,
    crate::capabilities::host::CAPABILITY,
    crate::capabilities::screen::CAPABILITY,
    crate::capabilities::forward::CAPABILITY,
    crate::capabilities::state::CAPABILITY,
    crate::capabilities::journal::CAPABILITY,
    crate::capabilities::plugins::CAPABILITY,
    crate::capabilities::txn::CAPABILITY,
    crate::capabilities::task::CAPABILITY,
];

/// The manual: every migrated capability's entry, then each of its tools with its sentence.
///
/// A capability with an empty guide has not migrated yet; it renders as nothing rather than as a
/// heading with no text. The guide is generated from the table, never hand-maintained beside it.
pub fn guide() -> String {
    let mut text = String::new();
    for capability in CAPABILITIES {
        if capability.guide.is_empty() {
            continue;
        }
        text.push_str("# ");
        text.push_str(capability.name);
        text.push('\n');
        text.push_str(capability.guide);
        text.push_str("\n\n");
        for tool in capability.tools {
            text.push_str("## ");
            text.push_str(tool.name);
            text.push('\n');
            text.push_str(tool.description);
            text.push_str("\n\n");
        }
    }
    text
}

/// The declaration for `name`, or `None` when no capability declares it.
pub fn tool(name: &str) -> Option<&'static ToolDef> {
    CAPABILITIES
        .iter()
        .flat_map(|capability| capability.tools)
        .find(|tool| tool.name == name)
}

/// Whether `name` is destructive: `Some(true)` for a write, `Some(false)` for a read, and `None`
/// for a name that is not in the registry at all. A caller that gets `None` denies.
pub fn is_destructive(name: &str) -> Option<bool> {
    tool(name).map(|tool| tool.destructive)
}
