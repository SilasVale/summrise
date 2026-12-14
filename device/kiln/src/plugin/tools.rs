//! The fixed MCP tool surface: its definitions, JSON Schema descriptions and argument checks.
//!
//! Every tool is one entry in [`TOOLS`]; a call is checked against its spec before any broker
//! request exists, so an unknown field or a missing required one never leaves the process.

use serde_json::{json, Map, Value};

use summrise_kiln::envelope::{
    KIND_ARTIFACTS, KIND_BUILD_STARTED, KIND_JOB_CANCEL, KIND_JOB_LOGS, KIND_JOB_STATUS,
    KIND_PREFLIGHT, KIND_PROJECTS, MAX_JOB_LOGS_CURSOR, MCP_JOB_LOGS_PAGE_BYTES,
};

use super::TOOL_NAMESPACE;

/// One fixed MCP tool definition. `name` is the bare local name: the host owns
/// the namespace and advertises `kiln.<name>` to clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub destructive: bool,
    pub properties: &'static [&'static str],
    pub required: &'static [&'static str],
    pub kind: &'static str,
}

impl ToolSpec {
    /// The device-facing name the broker's call token binds.
    pub fn advertised_name(&self) -> String {
        format!("{TOOL_NAMESPACE}.{}", self.name)
    }
}

/// The V1 tool surface is exactly these seven tools.
pub const TOOLS: &[ToolSpec] = &[
    ToolSpec {
        name: "projects",
        description: "List the configured projects available on the work host.",
        destructive: false,
        properties: &[],
        required: &[],
        kind: KIND_PROJECTS,
    },
    ToolSpec {
        name: "preflight",
        description: "Run a project's preflight checks without starting a build.",
        destructive: false,
        properties: &["project"],
        required: &["project"],
        kind: KIND_PREFLIGHT,
    },
    ToolSpec {
        name: "build.start",
        description: "Start a durable, idempotent compile of a configured project.",
        destructive: true,
        properties: &["project", "package", "jobs", "request_id"],
        required: &["project"],
        kind: KIND_BUILD_STARTED,
    },
    ToolSpec {
        name: "job.status",
        description: "Read the durable state of one compile job.",
        destructive: false,
        properties: &["job_id"],
        required: &["job_id"],
        kind: KIND_JOB_STATUS,
    },
    ToolSpec {
        name: "job.logs",
        description: "Read a bounded page of one job's build log.",
        destructive: false,
        properties: &["job_id", "cursor", "limit"],
        required: &["job_id"],
        kind: KIND_JOB_LOGS,
    },
    ToolSpec {
        name: "job.cancel",
        description: "Cancel one compile job and release its project lock.",
        destructive: true,
        properties: &["job_id"],
        required: &["job_id"],
        kind: KIND_JOB_CANCEL,
    },
    ToolSpec {
        name: "artifacts",
        description: "List the SHA-256 manifest entries of one job's artifacts.",
        destructive: false,
        properties: &["job_id"],
        required: &["job_id"],
        kind: KIND_ARTIFACTS,
    },
];

pub fn tool(name: &str) -> Option<&'static ToolSpec> {
    TOOLS.iter().find(|spec| spec.name == name)
}

/// JSON Schema descriptions, all closed objects.
pub fn tools_list() -> Value {
    let tools: Vec<Value> = TOOLS
        .iter()
        .map(|spec| {
            let mut properties = Map::new();
            for key in spec.properties {
                let schema = match *key {
                    "project" | "package" | "job_id" | "request_id" => {
                        json!({"type": "string", "minLength": 1, "maxLength": 256})
                    }
                    "jobs" => json!({"type": "integer", "minimum": 1, "maximum": 64}),
                    "cursor" => json!({
                        "type": "integer",
                        "minimum": 0,
                        "maximum": MAX_JOB_LOGS_CURSOR
                    }),
                    "limit" => json!({
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MCP_JOB_LOGS_PAGE_BYTES
                    }),
                    _ => json!({"type": "string"}),
                };
                properties.insert((*key).to_owned(), schema);
            }
            json!({
                "name": spec.name,
                "description": spec.description,
                "inputSchema": {
                    "type": "object",
                    "properties": properties,
                    "required": spec.required,
                    "additionalProperties": false
                },
                "annotations": {
                    "readOnlyHint": !spec.destructive,
                    "destructiveHint": spec.destructive,
                    "openWorldHint": false
                }
            })
        })
        .collect();
    json!({ "tools": tools })
}

/// Rejects unknown fields and required-field omissions before any broker call.
pub fn validate_arguments(spec: &ToolSpec, arguments: &Map<String, Value>) -> Result<(), String> {
    for key in arguments.keys() {
        if !spec.properties.contains(&key.as_str()) {
            return Err(format!("unknown field: {key}"));
        }
    }
    for key in spec.required {
        if !arguments.contains_key(*key) {
            return Err(format!("missing required field: {key}"));
        }
    }
    for (key, value) in arguments {
        match key.as_str() {
            "jobs" => {
                let Some(n) = value.as_u64() else {
                    return Err("jobs must be an integer".to_owned());
                };
                if !(1..=64).contains(&n) {
                    return Err("jobs is out of range".to_owned());
                }
            }
            "cursor" => {
                let Some(n) = value.as_u64() else {
                    return Err("cursor must be an integer".to_owned());
                };
                if n > MAX_JOB_LOGS_CURSOR {
                    return Err("cursor is out of range".to_owned());
                }
            }
            "limit" => {
                let Some(n) = value.as_u64() else {
                    return Err("limit must be an integer".to_owned());
                };
                if n == 0 || n > MCP_JOB_LOGS_PAGE_BYTES as u64 {
                    return Err("limit is out of range".to_owned());
                }
            }
            _ => {
                let Some(text) = value.as_str() else {
                    return Err(format!("{key} must be a string"));
                };
                if text.is_empty() || text.len() > 256 || text.chars().any(char::is_control) {
                    return Err(format!("{key} is invalid"));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn string<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing or invalid field: {key}"))
}

pub(super) fn number(args: &Map<String, Value>, key: &str) -> Option<u64> {
    args.get(key).and_then(Value::as_u64)
}
