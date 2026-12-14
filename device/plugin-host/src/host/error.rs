//! The one error shape every plugin operation returns: see [`PluginError`].

use std::fmt;
use std::time::Duration;

use serde_json::json;
use summrise_core::plugins::ManifestError;

use crate::session::SessionError;

/// Why a plugin operation failed, in the product's shape.
///
/// [`PluginError::to_text`] is the JSON `{code, message, action}` the spec says a plugin tool returns:
/// one sentence and one next action, never a bare "permission denied".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginError {
    /// The path does not resolve to a directory.
    InvalidPath {
        /// The path as the caller wrote it.
        path: String,
        /// What was wrong.
        detail: String,
    },
    /// `plugin.json` is missing, unreadable, or invalid.
    Manifest {
        /// The manifest's path.
        path: String,
        /// The rule that failed, as a sentence.
        detail: String,
    },
    /// The namespace or id is already installed.
    Duplicate {
        /// `namespace` or `id`.
        field: &'static str,
        /// The value that is taken.
        value: String,
    },
    /// The namespace is a built-in capability's name.
    ReservedNamespace {
        /// The namespace.
        namespace: String,
    },
    /// `command[0]` does not resolve.
    CommandMissing {
        /// The command as written.
        command: String,
    },
    /// A plugin tool name is not legal once namespaced.
    InvalidToolName {
        /// The plugin's namespace.
        namespace: String,
        /// The offending tool name.
        tool: String,
        /// The rule's sentence.
        detail: String,
    },
    /// A plugin tool would shadow a built-in or another plugin's tool.
    ToolCollision {
        /// The namespaced name.
        tool: String,
        /// Who already owns it.
        owner: String,
    },
    /// `plugins.inspect`: there is no directory at the path.
    InspectNotFound {
        /// The path as the caller wrote it.
        path: String,
    },
    /// `plugins.inspect`: the directory has no `plugin.json`.
    InspectNoManifest {
        /// The resolved directory.
        path: String,
    },
    /// `plugins.inspect`: the manifest is invalid.
    InspectInvalidManifest {
        /// The resolved directory.
        path: String,
        /// The rule that failed; its display is `{field}: {reason}`.
        error: ManifestError,
    },
    /// No plugin has that namespace.
    NotFound {
        /// The namespace.
        namespace: String,
    },
    /// The plugin exists but is not running.
    NotRunning {
        /// The namespace.
        namespace: String,
        /// Its current state.
        state: &'static str,
    },
    /// The running plugin does not advertise that tool.
    ToolNotFound {
        /// The namespaced name.
        tool: String,
    },
    /// The child could not be started.
    Spawn {
        /// The namespace.
        namespace: String,
        /// What the operating system said.
        detail: String,
    },
    /// A request got no answer in time. The plugin is not killed for a slow call.
    Timeout {
        /// The namespace.
        namespace: String,
        /// The method that was not answered.
        method: String,
        /// The deadline.
        timeout: Duration,
    },
    /// The plugin exited while a call was in flight.
    Exited {
        /// The namespace.
        namespace: String,
    },
    /// The plugin failed: a handshake, a tool error, or a start attempt.
    Failed {
        /// The namespace.
        namespace: String,
        /// The sentence.
        detail: String,
    },
    /// The plugin answered with a JSON-RPC error.
    Rpc {
        /// The namespace.
        namespace: String,
        /// The method.
        method: String,
        /// The plugin's code.
        code: i64,
        /// The plugin's message.
        message: String,
    },
    /// Writing to the plugin failed.
    Io {
        /// The namespace.
        namespace: String,
        /// What failed.
        detail: String,
    },
    /// The plugin answered something MCP does not allow.
    Protocol {
        /// The namespace.
        namespace: String,
        /// What was wrong.
        detail: String,
    },
}

impl PluginError {
    /// The machine-readable code the tool text carries.
    pub fn code(&self) -> &'static str {
        match self {
            PluginError::InvalidPath { .. } => "PLUGIN_PATH_INVALID",
            PluginError::Manifest { .. } => "PLUGIN_MANIFEST_INVALID",
            PluginError::Duplicate { .. } => "PLUGIN_ALREADY_INSTALLED",
            PluginError::ReservedNamespace { .. } => "PLUGIN_NAMESPACE_RESERVED",
            PluginError::CommandMissing { .. } => "PLUGIN_COMMAND_MISSING",
            PluginError::InvalidToolName { .. } => "PLUGIN_TOOL_NAME_INVALID",
            PluginError::ToolCollision { .. } => "PLUGIN_TOOL_COLLISION",
            PluginError::InspectNotFound { .. } => "NOT_FOUND",
            PluginError::InspectNoManifest { .. } => "NO_MANIFEST",
            PluginError::InspectInvalidManifest { .. } => "INVALID_MANIFEST",
            PluginError::NotFound { .. } => "PLUGIN_NOT_FOUND",
            PluginError::NotRunning { .. } => "PLUGIN_NOT_RUNNING",
            PluginError::ToolNotFound { .. } => "PLUGIN_TOOL_NOT_FOUND",
            PluginError::Spawn { .. } => "PLUGIN_SPAWN_FAILED",
            PluginError::Timeout { .. } => "PLUGIN_TIMEOUT",
            PluginError::Exited { .. } => "PLUGIN_EXITED",
            PluginError::Failed { .. } => "PLUGIN_FAILED",
            PluginError::Rpc { .. } => "PLUGIN_ERROR",
            PluginError::Io { .. } => "PLUGIN_IO",
            PluginError::Protocol { .. } => "PLUGIN_PROTOCOL",
        }
    }

    /// The next action the sentence names.
    pub fn action(&self) -> &'static str {
        match self {
            PluginError::InvalidPath { .. }
            | PluginError::Manifest { .. }
            | PluginError::Duplicate { .. }
            | PluginError::ReservedNamespace { .. }
            | PluginError::CommandMissing { .. }
            | PluginError::InvalidToolName { .. }
            | PluginError::ToolCollision { .. } => {
                "fix the plugin directory or its plugin.json, then plugins.add"
            }
            PluginError::InspectNotFound { .. } => {
                "check the directory path, then inspect it again"
            }
            PluginError::InspectNoManifest { .. } => "add a plugin.json, then plugins.add",
            PluginError::InspectInvalidManifest { .. } => "fix plugin.json, then plugins.add",
            PluginError::NotFound { .. } | PluginError::ToolNotFound { .. } => "plugins.list",
            PluginError::NotRunning { .. } => "plugins.restart",
            PluginError::Spawn { .. } | PluginError::Failed { .. } => {
                "plugins.restart, then plugins.logs"
            }
            PluginError::Timeout { .. } => "plugins.logs",
            PluginError::Exited { .. } => "plugins.restart",
            PluginError::Rpc { .. } | PluginError::Io { .. } | PluginError::Protocol { .. } => {
                "plugins.logs"
            }
        }
    }

    /// The JSON text a plugin tool returns as its result when it fails.
    pub fn to_text(&self) -> String {
        json!({
            "code": self.code(),
            "message": self.to_string(),
            "action": self.action(),
        })
        .to_string()
    }

    /// Turn a session error into the plugin-level error, naming the plugin.
    pub(super) fn from_session(namespace: &str, error: SessionError) -> PluginError {
        match error {
            SessionError::Timeout { method, timeout } => PluginError::Timeout {
                namespace: namespace.to_owned(),
                method,
                timeout,
            },
            SessionError::Rpc {
                method,
                code,
                message,
            } => PluginError::Rpc {
                namespace: namespace.to_owned(),
                method,
                code,
                message,
            },
            SessionError::Tool { text } => PluginError::Failed {
                namespace: namespace.to_owned(),
                detail: text,
            },
            SessionError::Exited => PluginError::Exited {
                namespace: namespace.to_owned(),
            },
            SessionError::Closed { method } => PluginError::Io {
                namespace: namespace.to_owned(),
                detail: format!("{method} was not sent: the plugin connection is closed"),
            },
            SessionError::Protocol(detail) => PluginError::Protocol {
                namespace: namespace.to_owned(),
                detail,
            },
            SessionError::Io(detail) => PluginError::Io {
                namespace: namespace.to_owned(),
                detail,
            },
        }
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PluginError::InvalidPath { path, detail } => {
                write!(f, "{path} is not a plugin directory: {detail}")
            }
            PluginError::Manifest { path, detail } => write!(f, "{path}: {detail}"),
            PluginError::Duplicate { field, value } => write!(
                f,
                "another plugin already uses the {field} {value:?}; remove it first or choose a different one"
            ),
            PluginError::ReservedNamespace { namespace } => write!(
                f,
                "the namespace {namespace:?} is a built-in capability; choose another namespace in plugin.json"
            ),
            PluginError::CommandMissing { command } => write!(
                f,
                "the command {command:?} was not found; use an absolute path or a program on PATH"
            ),
            PluginError::InvalidToolName {
                namespace,
                tool,
                detail,
            } => write!(
                f,
                "plugin {namespace} advertises a tool {tool:?} that cannot be called: {detail}"
            ),
            PluginError::ToolCollision { tool, owner } => {
                write!(f, "the tool {tool:?} is already provided by {owner}")
            }
            PluginError::InspectNotFound { path } => write!(f, "no directory at {path}"),
            PluginError::InspectNoManifest { path } => write!(f, "no plugin.json in {path}"),
            PluginError::InspectInvalidManifest { error, .. } => write!(f, "{error}"),
            PluginError::NotFound { namespace } => write!(f, "no plugin named {namespace}"),
            PluginError::NotRunning { namespace, state } => {
                write!(f, "plugin {namespace} is {state}, not running")
            }
            PluginError::ToolNotFound { tool } => {
                write!(f, "the running plugin does not advertise {tool}")
            }
            PluginError::Spawn { namespace, detail } => {
                write!(f, "plugin {namespace} could not be started: {detail}")
            }
            PluginError::Timeout {
                namespace,
                method,
                timeout,
            } => write!(
                f,
                "plugin {namespace} did not answer {method} within {} s",
                timeout.as_secs_f64()
            ),
            PluginError::Exited { namespace } => {
                write!(f, "plugin {namespace} exited while the call was in flight")
            }
            PluginError::Failed { namespace, detail } => write!(f, "plugin {namespace}: {detail}"),
            PluginError::Rpc {
                namespace,
                method,
                code,
                message,
            } => write!(
                f,
                "plugin {namespace} answered {method} with JSON-RPC error {code}: {message}"
            ),
            PluginError::Io { namespace, detail } => {
                write!(f, "plugin {namespace}: {detail}")
            }
            PluginError::Protocol { namespace, detail } => {
                write!(f, "plugin {namespace} spoke the wrong protocol: {detail}")
            }
        }
    }
}

impl std::error::Error for PluginError {}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn a_missing_directory_asks_for_the_path_not_another_plugins_add() {
        let error = PluginError::InspectNotFound {
            path: "C:\\no-such-plugin".to_owned(),
        };
        assert_eq!(error.code(), "NOT_FOUND");
        assert!(
            error.action().contains("check the directory path"),
            "the next action names the fix: {}",
            error.action()
        );
        let text: Value = serde_json::from_str(&error.to_text()).expect("JSON");
        assert!(text["message"]
            .as_str()
            .unwrap()
            .contains("no directory at"));
    }
}
