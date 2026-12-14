//! Kiln's MCP tool surface, driven exclusively through the Summrise broker.
//!
//! This module never opens an SSH connection, reads a profile, or inspects a
//! credential. Every remote operation is an `ssh.exec` request through the
//! [`summrise_plugin_sdk::PluginSdk`]; the host enforces the argv policy and
//! the destructive-consent token independently of what this plugin asks for.

mod argv;
mod artifacts;
mod constants;
mod envelope;
mod execute;
mod executor;
mod outcome;
mod redaction;
mod request_id;
mod tools;

// Three crate roots include this file, each using a different subset of the surface, so a
// given re-export is unused in at least one of them.
pub use argv::argv_for;
pub use execute::execute;
pub use executor::Executor;
#[allow(unused_imports)]
pub use executor::PluginExecutor;
pub use outcome::ToolOutcome;
pub use redaction::redact;
#[allow(unused_imports)]
pub use tools::{tool, tools_list, validate_arguments, ToolSpec, TOOLS};

/// The namespace the host prefixes onto every tool this plugin advertises.
pub const TOOL_NAMESPACE: &str = "kiln";
/// The only SSH profile the Kiln plugin may ask the broker to use.
pub const PROFILE: &str = "work-build";
