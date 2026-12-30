//! The capability implementations and the tool table the device owns.
//!
//! Whether a tool is destructive — the fact `POST /api/authorize`'s decision needs — is
//! `summrise_core::registry::is_destructive`: one table in `core`, declared by the capabilities
//! themselves (design §4.5). This module no longer keeps a second copy. A name the registry does not
//! know is not a tool the device offers, so the handler denies it instead of asking `core` a question
//! about a capability that does not exist.

pub mod browser;
pub mod files;
pub mod forward;
pub(crate) mod forward_allowlist;
pub(crate) mod forward_events;
pub mod host;
pub mod journal;
pub mod loops;
pub mod memory;
pub mod monitor;
pub(crate) mod owned;
pub mod plugins;
pub mod records;
pub mod runs;
pub mod screen;
pub mod ssh;
pub mod state;
pub mod system;
pub mod task;
pub mod terminal;
pub mod txn;

/// The `destructive` question, answered by the registry and not by this crate.
///
/// Kept as a name the HTTP handler already calls; the value is `core`'s.
pub use summrise_core::registry::is_destructive as destructive;

/// The context a migrated capability's tools need. A capability takes exactly what it reads, so a
/// module cannot reach for the device's config, its audit or another capability.
pub struct Ctx<'a> {
    /// The door the call arrived through: the author of anything the capability writes on the
    /// caller's behalf (a session's holder, a goal's author). Attribution only; it gates nothing.
    pub holder: summrise_core::Holder,
    /// The `workspace` root `files` is sandboxed to.
    pub files_root: &'a std::path::Path,
    /// The optional `shared` root.
    pub files_shared_root: Option<&'a std::path::Path>,
    /// This machine's memory store.
    pub memory: &'a memory::Memory,
    /// This machine's operation records.
    pub records: &'a records::Records,
    /// This machine's repro-channel records: the loop reports and the one running loop.
    pub loops: &'a std::sync::Arc<loops::Loops>,
    /// The loop driver for this call (only a `loops.*` call carries one): it turns one repro
    /// action into the ordinary authorized tool dispatch.
    pub loop_driver: Option<&'a std::sync::Arc<dyn loops::LoopDriver>>,
    /// The live sessions, one registry per device.
    pub terminal: &'a terminal::PtyRegistry,
    /// The declared units of work, one registry per process.
    pub txns: &'a crate::txns::TxnRegistry,
    /// The one headless browser this machine starts lazily.
    pub browser: &'a browser::BrowserRegistry,
    /// The carried transaction's work Session, when the call has one.
    pub session: Option<String>,
    /// The task this call is bound to, when it has one (object attribution for capabilities).
    pub task: Option<&'a summrise_core::TaskId>,
    /// The AI client attribution for this call, when captured or server-stamped.
    pub client: Option<&'a summrise_core::ClientAttribution>,
    /// The per-call trace (`trace.call`) the journal pair and task events carry.
    pub trace: &'a str,
    /// The journal `subject` for task events published from a capability.
    pub subject: Option<&'a serde_json::Value>,
    /// The process audit log, for the task capability's expiry rows under capacity pressure.
    pub audit: &'a crate::mcp::Audit,
    /// The carried transaction's **work** session, when the call has one. This is deliberately a
    /// different value from `session` (the terminal session): it is the attribution key a baseline
    /// is stored under, so a write on one work session can never lend its before-bytes to another.
    pub work_session: Option<String>,
    /// The one boot-scoped baseline store, shared by the MCP service and the panel.
    pub baselines: &'a crate::files_baseline::Baselines,
    /// The reachability watches.
    pub monitor: &'a std::sync::Arc<monitor::MonitorRegistry>,
    /// The run history.
    pub runs: &'a std::sync::Arc<runs::Runs>,
    /// The forward rules.
    pub forwards: &'a std::sync::Arc<forward::ForwardRegistry>,
    /// Where the device keeps its files (the facts read the boot journal there).
    pub data_dir: &'a std::path::Path,
    /// Whether the launcher started this process, and the hook that asks it to restart.
    pub supervised: bool,
    pub restart: &'a crate::restart::Hook,
    /// This process's live record, when it has one.
    pub bus: Option<&'a summrise_bus::Bus>,
    /// The plugin host.
    pub plugins: &'a std::sync::Arc<crate::plugins::host::PluginHost>,
    /// The device's own state document.
    pub store: &'a crate::store::Store,
    /// The release version the health answer reports.
    pub release_version: &'a str,
    /// The target-side deadline/cancel control for a forwarded MCP call (O10); `None` on local
    /// doors and in tests. A capability that can be cancelled (`runs.exec`) consults it.
    pub control: Option<&'a crate::remote::CallControl>,
}

/// Whether a migrated capability declares `tool`.
pub fn owns(tool: &str) -> bool {
    files::owns(tool)
        || memory::owns(tool)
        || records::owns(tool)
        || loops::owns(tool)
        || terminal::owns(tool)
        || txn::owns(tool)
        || browser::owns(tool)
        || monitor::owns(tool)
        || runs::owns(tool)
        || task::owns(tool)
        || system::owns(tool)
        || forward::owns(tool)
        || host::owns(tool)
        || journal::owns(tool)
        || plugins::owns(tool)
        || screen::owns(tool)
        || state::owns(tool)
}

/// Every tool a migrated capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    files::names()
        .chain(memory::names())
        .chain(records::names())
        .chain(loops::names())
        .chain(terminal::names())
        .chain(txn::names())
        .chain(browser::names())
        .chain(monitor::names())
        .chain(runs::names())
        .chain(task::names())
        .chain(system::names())
        .chain(forward::names())
        .chain(host::names())
        .chain(journal::names())
        .chain(plugins::names())
        .chain(screen::names())
        .chain(state::names())
}

/// Run a migrated capability's tool.
pub async fn call(
    tool: &str,
    arguments: serde_json::Map<String, serde_json::Value>,
    ctx: &Ctx<'_>,
) -> Result<String, crate::mcp::ToolError> {
    if files::owns(tool) {
        return files::call(tool, arguments, ctx);
    }
    if memory::owns(tool) {
        return memory::call(ctx.memory, tool, arguments);
    }
    if records::owns(tool) {
        return records::call(ctx.records, tool, arguments, ctx);
    }
    if loops::owns(tool) {
        return loops::call(tool, arguments, ctx).await;
    }
    if terminal::owns(tool) {
        return terminal::call_traced(
            ctx.terminal,
            &ctx.holder,
            ctx.task,
            tool,
            arguments,
            ctx.trace,
            ctx.subject,
            ctx.control,
        )
        .await;
    }
    if txn::owns(tool) {
        return txn::call(tool, arguments, ctx);
    }
    if task::owns(tool) {
        return task::call(tool, arguments, ctx).await;
    }
    if browser::owns(tool) {
        return browser::call_for_ctx(ctx, tool, arguments).await;
    }
    if monitor::owns(tool) {
        return monitor::call(ctx.monitor, tool, arguments).await;
    }
    if runs::owns(tool) {
        return runs::call_for_ctx(ctx, tool, arguments).await;
    }
    if system::owns(tool) {
        return system::call(tool, arguments).await;
    }
    if forward::owns(tool) {
        return forward::call(ctx.forwards, tool, arguments);
    }
    if host::owns(tool) {
        return host::call(tool, arguments, ctx.data_dir, ctx.supervised, ctx.restart);
    }
    if journal::owns(tool) {
        return journal::call(tool, arguments, ctx.bus);
    }
    if plugins::owns(tool) {
        return plugins::call(ctx.plugins, tool, arguments).await;
    }
    if screen::owns(tool) {
        return screen::call(tool, arguments).await;
    }
    if state::owns(tool) {
        return state::call(tool, arguments, ctx.store, ctx.release_version, ctx.bus);
    }
    Err(crate::mcp::ToolError::Internal(format!(
        "{tool}: no migrated capability declares it"
    )))
}
