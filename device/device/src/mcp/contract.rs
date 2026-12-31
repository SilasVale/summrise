//! The v2.2.16 AI hard contract: the shared `initialize.instructions` SOP and the executable
//! refusal sentences/`next` steps for the two AI doors (`/mcp`, `/mcp/all`).
//!
//! Only the AI doors enforce it: local `/mcp` (the registry sets `CallContext::enforce_contract`)
//! and the `/mcp/all` target (the gateway stamps `"contract": true` into the forwarded
//! `_summrise_gateway_client` member, and the raw dispatch enforces only a mesh arrival with that
//! marker). Page bridges and retained legacy/raw doors stay exempt and keep their old behavior.

use serde_json::{json, Value};
use summrise_core::ClientAttribution;

/// The sentence a missing or invalid client identity is refused with (docs/CONNECT-MCP.md).
pub(crate) const CLIENT_IDENTITY_REQUIRED_MESSAGE: &str = "This client has no identity. Add \
X-Summrise-Client-Id and X-Summrise-Client-Name in the MCP client config and reconnect.";

/// The sentence a work call outside a running task is refused with (docs/CONNECT-MCP.md).
pub(crate) const TASK_REQUIRED_MESSAGE: &str =
    "This call needs a running task. Call task.begin({title: \"...\"}) and retry.";

/// The hint a bad/missing `task.begin.title` carries beside `-32602` / `task_title_invalid`.
pub(crate) const TASK_TITLE_INVALID_HINT: &str = "Pass task.begin with a title: one non-empty \
line of 1..=200 characters and no control characters; plan is optional.";

/// The short SOP every AI door puts in `initialize.instructions` (under 1.5 KiB with the door
/// preamble: the `initialize_result` and aggregate tests pin the total).
///
/// The task workflow, the automatic operation-record save, the required identity headers, the
/// ambient read exception, and the no-approval/owner-stop rule are what a model must know before
/// its first call.
pub(crate) const SOP: &str = "Workflow: call task.begin with a title (plan optional) before work, \
make calls under that running task (the current task, or _meta.summrise.task; no task_id is \
needed per call), and call task.end with outcome completed or aborted when done. When a task \
finishes a non-trivial or repeatable procedure, automatically save an operation record before \
task.end with records.save or task.end's record, without asking the operator; read any \
related_records task.begin returns with records.get first. task.list and task.status recover a \
task after reconnect. Ambient reads (state.get, host.facts, runs.list/get/status, \
plugins.list/inspect, terminal.list, browser.list, monitor.list/status, forward.list, \
system.process_list, journal.*) need no task. Every tools/call must send X-Summrise-Client-Id \
(stable, [A-Za-z0-9._-]{1,64}) and X-Summrise-Client-Name headers; missing identity is refused \
client_identity_required and a non-ambient call with no running task is refused task_required. \
Each refusal names its code and next step in structuredContent. There is no per-call approval \
surface: a call that needs approval fails approval_unavailable, and stop/resume is an owner \
action in the desktop tray/menu or scripts/operator-stop.";

/// Which identity header(s) an enforced AI-door call is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MissingIdentity {
    pub(crate) id: bool,
    pub(crate) name: bool,
}

/// The identity a call still needs under the hard contract, or `None` when both are present.
///
/// On an enforced door the client attribution is header-only (no session/clientInfo/fallback), so
/// `client.is_none()` means `X-Summrise-Client-Name` was absent or had no usable character, and
/// `client_id.is_none()` means `X-Summrise-Client-Id` was absent or had an invalid shape.
pub(crate) fn missing_identity(
    client: Option<&ClientAttribution>,
    client_id: Option<&str>,
) -> Option<MissingIdentity> {
    let id = client_id.is_none();
    let name = client.is_none();
    (id || name).then_some(MissingIdentity { id, name })
}

/// The structured `structuredContent` a `client_identity_required` refusal carries: the missing
/// header names and the configuration step to take.
pub(crate) fn client_identity_data(missing: MissingIdentity) -> Value {
    let mut headers = Vec::new();
    if missing.id {
        headers.push("X-Summrise-Client-Id");
    }
    if missing.name {
        headers.push("X-Summrise-Client-Name");
    }
    json!({
        "code": "client_identity_required",
        "missing": headers,
        "hint": CLIENT_IDENTITY_REQUIRED_MESSAGE,
        "next": {
            "action": "configure_mcp_client",
            "headers": headers,
            "reconnect": true,
        },
    })
}

/// The structured `structuredContent` a `task_required` refusal carries: the executable next step.
pub(crate) fn task_required_data() -> Value {
    json!({
        "code": "task_required",
        "hint": "Call task.begin({title: \"...\"}) and retry.",
        "next": {
            "tool": "task.begin",
            "arguments": { "title": "..." },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sop_is_short_and_names_the_rules() {
        assert!(
            SOP.len() < 1536,
            "the SOP stays short enough to inject into a system prompt: {} bytes",
            SOP.len()
        );
        for fact in [
            "task.begin",
            "task.end",
            "outcome",
            "records.save",
            "task.end's record",
            "automatically save",
            "without asking the operator",
            "related_records",
            "records.get",
            "X-Summrise-Client-Id",
            "X-Summrise-Client-Name",
            "client_identity_required",
            "task_required",
            "approval_unavailable",
            "task.list",
            "ambient",
        ] {
            assert!(SOP.contains(fact), "the SOP names {fact:?}: {SOP}");
        }
    }

    #[test]
    fn the_sop_and_record_guides_instruct_automatic_saving_before_task_end() {
        use summrise_core::capabilities::{records as records_capability, task as task_capability};

        let save = records_capability::CAPABILITY
            .tools
            .iter()
            .find(|tool| tool.name == "records.save")
            .expect("records.save is declared");
        let task_end = task_capability::CAPABILITY
            .tools
            .iter()
            .find(|tool| tool.name == "task.end")
            .expect("task.end is declared");
        for (label, text) in [
            ("MCP SOP", SOP),
            ("records guide", records_capability::GUIDE),
            ("records.save description", save.description),
            ("task guide", task_capability::GUIDE),
            ("task.end description", task_end.description),
        ] {
            assert!(
                text.contains("automatically") || text.contains("automatically save"),
                "{label} says the save is automatic: {text}"
            );
            assert!(
                text.contains("records.save"),
                "{label} names records.save: {text}"
            );
            assert!(
                (text.contains("before task.end") || text.contains("before ending"))
                    || (text.contains("before") && text.contains("task.end")),
                "{label} places the save before ending the task: {text}"
            );
            assert!(
                text.contains("without asking the operator")
                    || text.contains("do not ask the operator"),
                "{label} says not to ask the operator: {text}"
            );
        }
        assert!(
            SOP.contains("related_records task.begin returns with records.get first"),
            "the SOP tells the model to read related_records first: {SOP}"
        );
    }

    #[test]
    fn each_missing_identity_header_is_named_and_the_next_step_says_configure() {
        let client = ClientAttribution::sanitized("Harness", Some("1.0"));
        assert!(missing_identity(client.as_ref(), Some("dsh-local")).is_none());
        let only_name = missing_identity(None, Some("dsh-local")).expect("name missing");
        assert!(!only_name.id && only_name.name);
        let data = client_identity_data(only_name);
        assert_eq!(data["code"], "client_identity_required");
        assert_eq!(data["missing"], json!(["X-Summrise-Client-Name"]));
        assert_eq!(data["next"]["action"], "configure_mcp_client");
        assert_eq!(data["next"]["headers"], json!(["X-Summrise-Client-Name"]));
        assert_eq!(data["next"]["reconnect"], true);

        let both = missing_identity(None, None).expect("both missing");
        let data = client_identity_data(both);
        assert_eq!(
            data["missing"],
            json!(["X-Summrise-Client-Id", "X-Summrise-Client-Name"])
        );

        let task = task_required_data();
        assert_eq!(task["code"], "task_required");
        assert_eq!(task["next"]["tool"], "task.begin");
        assert_eq!(task["next"]["arguments"]["title"], "...");
    }
}
