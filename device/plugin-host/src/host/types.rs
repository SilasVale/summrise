//! The shapes a plugin's row is reported in: its state word, its status, its tools,
//! its inspection, and the timings the supervisor runs on.

use std::time::Duration;

use serde_json::{json, Value};

/// The backoff schedule's first delay and its cap (design §8.2: 1, 2, 4, 8, 16, 30 s).
const DEFAULT_RETRY_BASE_MS: u64 = 1_000;
/// The largest delay between restart attempts.
const DEFAULT_RETRY_CAP_MS: u64 = 30_000;

/// What a plugin's row says. The words are the page's (`Running`, `Starting`, `Stopped`, `Failed`),
/// lowercased on the wire exactly as the plan's contract states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginState {
    /// Spawning, initializing, or listing tools.
    Starting,
    /// Initialized and advertising tools.
    Running,
    /// Registered, not running (at boot before `start_all`, or after removal/stop).
    Stopped,
    /// The last start or health check failed; the supervisor may be waiting to retry.
    Failed,
}

impl PluginState {
    /// The wire value.
    pub fn as_str(self) -> &'static str {
        match self {
            PluginState::Starting => "starting",
            PluginState::Running => "running",
            PluginState::Stopped => "stopped",
            PluginState::Failed => "failed",
        }
    }
}

/// One plugin as `plugins.list` reports it (the plan's fixed JSON shape).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginStatus {
    /// The manifest's stable id.
    pub id: String,
    /// The tool namespace.
    pub namespace: String,
    /// The human name.
    pub name: String,
    /// The plugin's version.
    pub version: String,
    /// The one-sentence description, when it has one.
    pub description: Option<String>,
    /// The state machine's current word.
    pub state: PluginState,
    /// How many tools the plugin currently contributes (zero unless running).
    pub tools: usize,
    /// The registered source directory.
    pub path: String,
    /// Why the last start or health check failed, when one did.
    pub last_error: Option<String>,
}

impl PluginStatus {
    /// The exact object `plugins.list` returns.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "namespace": self.namespace,
            "name": self.name,
            "version": self.version,
            "description": self.description,
            "state": self.state.as_str(),
            "tools": self.tools,
            "path": self.path,
            "last_error": self.last_error,
        })
    }
}

/// One plugin tool as the catalogue advertises it: namespaced, with the destructive fact resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginToolView {
    /// `<namespace>.<tool>` — the name a client calls.
    pub name: String,
    /// A human title, when the plugin supplied one.
    pub title: Option<String>,
    /// The plugin's one-line description, when it supplied one.
    pub description: Option<String>,
    /// The plugin's input schema.
    pub input_schema: Value,
    /// MCP's `readOnlyHint`, passed through.
    pub read_only: Option<bool>,
    /// MCP's `destructiveHint`, passed through as the plugin wrote it (absent means the MCP default,
    /// which is destructive); `destructive` is the fact computed with that default.
    pub destructive_hint: Option<bool>,
    /// The destructive fact as this view resolves it, for display. The device authorizes with the
    /// advertised `destructive_hint` (absent means destructive), never with this field.
    pub destructive: bool,
    /// MCP's `idempotentHint`, passed through.
    pub idempotent: Option<bool>,
    /// MCP's `openWorldHint`, passed through.
    pub open_world: Option<bool>,
}

/// One plugin directory's manifest, read without starting or recording anything.
///
/// The console's add sheet validates a path on blur with this shape; it is deliberately narrower than
/// [`PluginStatus`] because nothing has been installed yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginInspection {
    /// The manifest's `id`.
    pub id: String,
    /// The namespace the plugin would take.
    pub namespace: String,
    /// The human name.
    pub name: String,
    /// The plugin's version.
    pub version: String,
    /// The one-sentence description, when present.
    pub description: Option<String>,
}

impl PluginInspection {
    /// The exact object `plugins.inspect` returns.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "namespace": self.namespace,
            "name": self.name,
            "version": self.version,
            "description": self.description,
        })
    }
}

/// The timings the supervisor runs on. Production uses [`Options::default`] (the spec's numbers);
/// tests shorten them so a restart is observable without waiting a minute.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// How long spawn + initialize + tools/list may take.
    pub startup_timeout: Duration,
    /// How often a running plugin is pinged.
    pub ping_interval: Duration,
    /// How long one ping may take.
    pub ping_timeout: Duration,
    /// How long one `tools/call` may take.
    pub call_timeout: Duration,
    /// The first backoff delay.
    pub retry_base: Duration,
    /// The backoff cap.
    pub retry_cap: Duration,
    /// The window the five-start budget counts over.
    pub start_window: Duration,
    /// How many starts are allowed in the window before the plugin stays failed.
    pub max_starts: usize,
    /// How long a stopped plugin gets between stdin EOF and the kill.
    pub stop_grace: Duration,
    /// How often the supervisor looks at the state.
    pub tick: Duration,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            startup_timeout: Duration::from_secs(10),
            ping_interval: Duration::from_secs(30),
            ping_timeout: Duration::from_secs(5),
            call_timeout: Duration::from_secs(120),
            retry_base: Duration::from_millis(DEFAULT_RETRY_BASE_MS),
            retry_cap: Duration::from_millis(DEFAULT_RETRY_CAP_MS),
            start_window: Duration::from_secs(300),
            max_starts: 5,
            stop_grace: Duration::from_secs(2),
            tick: Duration::from_millis(500),
        }
    }
}
