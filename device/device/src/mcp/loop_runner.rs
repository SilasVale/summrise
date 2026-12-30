//! The device side of repro loops: the [`LoopDriver`] the loop worker calls, and the path/authority
//! preflight that makes a loop no more powerful than the credential that started it.
//!
//! **No new permission.** Every action is checked against the same rules an ordinary call meets:
//! - the tool must be in [`summrise_core::capabilities::loops::LOOP_TOOLS`];
//! - an AI caller's tool profile must include it;
//! - `authorize` must not `Deny`, and the device-local approval policy (`ask_tools` /
//!   `browser_actions`) must not `Ask` — a tool that would prompt is refused `loop_tool_denied`
//!   and never runs, because a loop never waits for a person;
//! - the action's arguments must satisfy the tool's own schema and semantic rules;
//! - every path/working directory must resolve inside the record's `workspace_root` (itself inside
//!   this device's files root or shared root), and is then rewritten to the tool's own path
//!   convention (`files.*` relative to the files/shared root, `runs.exec.cwd` relative to the
//!   files root) before the ordinary dispatch runs.
//!
//! Each action is executed through the ordinary `DeviceServer::invoke` path with its own audit pair
//! (`loop_id`, `started_by`, `task_id`, `call` trace, `holder`/credential facts, no body) and a
//! normal tool result is observed: for `runs.exec` the exit code, run id and stdout+stderr (used
//! only for `expect`); for `files.read` the content; otherwise the raw answer. A nonzero run exit is
//! an `ExecutedFailure` and is still observed as `exit_code`, so `expect.exit_code` can match it.

use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use crate::capabilities::records::ReproAction;
use serde_json::{json, Map, Value};
use summrise_core::capabilities::loops::LOOP_TOOLS;
use summrise_core::grant::CLOCK_SKEW_MS;
use summrise_core::{
    authorize, registry, ApprovalState, ClientAttribution, Ctx as AuthCtx, Decision, Grant, Holder,
    Subject, TaskId, ToolCall,
};

use super::call_args::{validate_semantic_arguments, validate_tool_arguments, SemanticFailure};
use super::media::Transport;
use super::operator::client_key;
use super::task_lifecycle::is_operator;
use super::{Arrival, AuditIdentity, Caller, DeviceServer, ToolError};
use crate::capabilities::loops::{
    LoopActionResult, LoopDriver, LoopExecMeta, LoopFuture, LoopRefusal,
};
use crate::operator::access::{profile_allows, AiProfile};
use crate::operator::policy::{self, PolicyAction};

/// The owned authorization facts a loop needs after the starting call has returned: the same
/// credential, scope/allowlist, profile, policy key and attribution that call carried.
#[derive(Clone, Debug)]
pub(crate) struct LoopAuth {
    /// The holder the actions run as (the scoped holder when a fleet token carried a client id).
    pub holder: Holder,
    /// `true` for the owner/panel doors (`Subject::Owner`, no grant; everything local is allowed).
    owner_like: bool,
    /// The credential's tool patterns/scopes.
    scopes: Vec<String>,
    /// Whether destructive tools are allowed under this credential.
    allow_destructive: bool,
    /// Whether this is an AI door credential (profile and attribution apply).
    ai: bool,
    /// The captured AI profile at start (all whitelisted loop tools are in core; kept for honesty).
    profile: Option<AiProfile>,
    /// The policy-store key for the approval policy (`install`, `token:<id>`, ...).
    policy_key: Option<String>,
    /// The arrival kind (for `authorize`'s transport rule).
    arrival: Arrival,
    /// The captured client attribution, when any.
    pub client: Option<ClientAttribution>,
    /// The audit identity facts of the starting credential.
    holder_kind: &'static str,
    holder_id: String,
    caller_device_id: Option<String>,
    credential_kind: &'static str,
    credential_id: String,
    scope: &'static str,
    /// The holder identity that started the loop (also `started_by` on audit rows).
    pub started_by: String,
}

impl LoopAuth {
    fn authorize(&self, tool: &str, destructive: bool) -> Decision {
        let grant = if self.owner_like {
            None
        } else {
            Some(Grant {
                tool_patterns: self.scopes.clone(),
                expires_at_ms: i64::MAX,
                auto_for_destructive: self.allow_destructive,
            })
        };
        let subject = if self.owner_like {
            Subject::Owner
        } else {
            Subject::Key {
                id: self.holder.identity(),
                scopes: self.scopes.clone(),
            }
        };
        let ctx = AuthCtx {
            subject,
            grant: grant.as_ref(),
            transport: self.arrival.transport(),
            approval: ApprovalState::NotRequired,
            now_ms: crate::http::now_ms().saturating_sub(CLOCK_SKEW_MS),
        };
        authorize(&ctx, &ToolCall::new(tool.to_owned(), destructive))
    }
}

/// Build the owned loop authority from the call that is starting the loop.
pub(crate) fn build_auth(
    server: &DeviceServer,
    caller: Caller<'_>,
    holder: &Holder,
    client: Option<&ClientAttribution>,
    _task_id: Option<&TaskId>,
) -> LoopAuth {
    let credential = caller.credential(holder);
    let ai_key = server.ai_client_key(caller);
    let profile = ai_key
        .as_ref()
        .map(|key| server.operator.access.profile_for_key(key));
    let (owner_like, scopes, allow_destructive, ai) = match caller {
        Caller::Owner => (true, vec!["*".to_owned()], true, true),
        Caller::Panel => (true, vec!["*".to_owned()], true, false),
        Caller::Granted { grant, .. } => (
            false,
            grant.tools.clone(),
            grant.allow_destructive,
            ai_key.is_some(),
        ),
        Caller::Console {
            scopes,
            allow_destructive,
            ..
        } => (false, scopes.to_vec(), allow_destructive, ai_key.is_some()),
        Caller::Direct {
            scopes,
            allow_destructive,
            ..
        } => (false, scopes.to_vec(), allow_destructive, ai_key.is_some()),
        Caller::Principal { principal, .. } => (
            false,
            vec!["*".to_owned()],
            principal.allow_destructive,
            ai_key.is_some(),
        ),
    };
    let policy_key = client_key(caller, holder);
    LoopAuth {
        holder: holder.clone(),
        owner_like,
        scopes,
        allow_destructive,
        ai,
        profile,
        policy_key,
        arrival: caller.arrival(),
        client: client.cloned(),
        holder_kind: credential.holder_kind,
        holder_id: credential.holder_id,
        caller_device_id: credential.caller_device_id,
        credential_kind: credential.credential_kind,
        credential_id: credential.credential_id,
        scope: credential.scope,
        started_by: holder.identity(),
    }
}

/// The loop audit facts for a `loops.*` call row: the loop named in its arguments (when it names
/// one) and the holder that started/asked for it. `(None, None)` for every other tool, so call rows
/// keep their exact prior shape.
pub(crate) fn audit_facts(
    name: &str,
    arguments: &Map<String, Value>,
    holder: &Holder,
) -> (Option<String>, Option<String>) {
    if !name.starts_with("loops.") {
        return (None, None);
    }
    let loop_id = arguments
        .get("loop_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    (loop_id, Some(holder.identity()))
}

/// The driver an ordinary `loops.*` call hands to the loop registry: a clone of the server and the
/// starting call's authority, so the worker can execute actions after that call has returned.
pub(crate) fn driver_for(
    server: &DeviceServer,
    caller: Caller<'_>,
    holder: &Holder,
    client: Option<&ClientAttribution>,
    task_id: Option<&TaskId>,
) -> Arc<dyn LoopDriver> {
    Arc::new(DeviceLoopDriver {
        server: server.clone(),
        auth: build_auth(server, caller, holder, client, task_id),
    })
}

/// The one [`LoopDriver`] implementation: ordinary device dispatch under the starting authority.
pub(crate) struct DeviceLoopDriver {
    server: DeviceServer,
    auth: LoopAuth,
}

impl DeviceLoopDriver {
    fn refusal(&self, tool: &str, reason: &str, detail: impl Into<String>) -> LoopRefusal {
        LoopRefusal::tool_denied(tool, reason, detail)
    }

    fn preflight_inner(
        &self,
        index: usize,
        action: &ReproAction,
        workspace_root: &str,
    ) -> Result<ReproAction, LoopRefusal> {
        let tool = action.tool.as_str();
        if !LOOP_TOOLS.contains(&tool) {
            return Err(self.refusal(
                tool,
                "not_whitelisted",
                format!(
                    "`{tool}` is not in the loop whitelist ({}); operator-only, records/loops, plugins, process-kill, restart and shutdown tools are never loopable, and a repro action may only run tools from that list",
                    LOOP_TOOLS.join(", ")
                ),
            ));
        }
        let destructive = match registry::is_destructive(tool) {
            Some(destructive) => destructive,
            None => {
                return Err(self.refusal(
                    tool,
                    "unknown_tool",
                    format!("`{tool}` is not a tool this device declares"),
                ))
            }
        };
        if self.auth.ai {
            if let Some(profile) = self.auth.profile {
                if !profile_allows(profile, tool) {
                    return Err(self.refusal(
                        tool,
                        "profile",
                        format!(
                            "the credential's AI tool profile `{}` does not include `{tool}`",
                            profile.as_str()
                        ),
                    ));
                }
            }
        }
        let decision = self.auth.authorize(tool, destructive);
        let authorize_ask = match &decision {
            Decision::Deny { reason } => {
                return Err(self.refusal(
                    tool,
                    "not_allowed",
                    format!("the current credential is not allowed `{tool}` ({reason})"),
                ))
            }
            Decision::Ask { .. } => true,
            Decision::Allow => false,
        };
        if !is_operator(&self.auth.holder) {
            let key = self.auth.policy_key.clone().unwrap_or_default();
            let scope = self.server.operator.policy.effective(&key);
            if policy::policy_action(tool, &scope, authorize_ask) == PolicyAction::Ask {
                return Err(self.refusal(
                    tool,
                    "requires_approval",
                    format!(
                        "the current approval policy asks for `{tool}` before it runs, and loops never prompt; an approval-required tool cannot be looped until the policy is changed to allow it (changing policy is never part of starting a loop)"
                    ),
                ));
            }
        }
        if let Err(message) = validate_tool_arguments(tool, &action.arguments, &self.server.plugins)
        {
            return Err(LoopRefusal::invalid(index, "arguments", message));
        }
        match validate_semantic_arguments(tool, &action.arguments) {
            Ok(()) => {}
            Err(SemanticFailure::Arguments(message)) | Err(SemanticFailure::Refused(message)) => {
                return Err(LoopRefusal::invalid(index, "arguments", message))
            }
        }
        self.resolve_action(index, action, workspace_root)
    }

    /// Resolve `workspace_root` against the device roots: it must name an existing directory inside
    /// the files root (or the shared root), and it decides which root the action paths are relative
    /// to before they are rewritten for the tools.
    fn workspace(&self, workspace_root: &str) -> Result<Workspace, LoopRefusal> {
        let invalid = |message: String| LoopRefusal {
            code: "record_invalid",
            message: message.clone(),
            data: json!({
                "code": "record_invalid",
                "field": "repro.workspace_root",
                "message": message,
                "next": "set repro.workspace_root to an existing directory inside this device's files root (or shared root) with records.update, then start the loop again; nothing ran",
            }),
        };
        let files_root = std::fs::canonicalize(&self.server.files_root)
            .unwrap_or_else(|_| self.server.files_root.clone());
        let shared_root = self
            .server
            .files_shared_root
            .as_ref()
            .and_then(|root| std::fs::canonicalize(root).ok());
        let raw = Path::new(workspace_root.trim());
        if workspace_root.trim().is_empty() {
            return Err(invalid("workspace_root is empty".to_owned()));
        }
        let candidate = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            files_root.join(raw)
        };
        let canonical = match std::fs::canonicalize(&candidate) {
            Ok(canonical) => canonical,
            Err(_) => {
                return Err(invalid(format!(
                    "workspace_root `{workspace_root}` does not exist or cannot be resolved"
                )))
            }
        };
        if !canonical.is_dir() {
            return Err(invalid(format!(
                "workspace_root `{workspace_root}` is not a directory"
            )));
        }
        let in_files = canonical.starts_with(&files_root);
        let in_shared = shared_root
            .as_ref()
            .is_some_and(|root| canonical.starts_with(root));
        if !in_files && !in_shared {
            return Err(invalid(format!(
                "workspace_root `{workspace_root}` is outside this device's files root ({}); a repro action may only work inside the device's files root or shared root",
                files_root.display()
            )));
        }
        // The files root wins when a shared root is nested inside it.
        let shared = !in_files && in_shared;
        Ok(Workspace {
            root: canonical,
            files_root,
            shared_root,
            shared,
        })
    }

    fn resolve_action(
        &self,
        index: usize,
        action: &ReproAction,
        workspace_root: &str,
    ) -> Result<ReproAction, LoopRefusal> {
        let workspace = self.workspace(workspace_root)?;
        let mut arguments = action.arguments.clone();
        match action.tool.as_str() {
            "runs.exec" => {
                if workspace.shared {
                    return Err(LoopRefusal::invalid(
                        index,
                        "arguments.cwd",
                        "runs.exec can only start inside the device's files root; this record's workspace_root is in the shared root",
                    ));
                }
                let cwd_value = arguments.get("cwd").cloned();
                let target = match cwd_value.as_ref() {
                    None | Some(Value::Null) => workspace.root.clone(),
                    Some(Value::String(raw)) if raw.is_empty() => workspace.root.clone(),
                    Some(Value::String(raw)) => {
                        let candidate = Path::new(raw);
                        let resolved =
                            resolve_inside(&workspace.root, candidate).map_err(|message| {
                                LoopRefusal::invalid(
                                    index,
                                    "arguments.cwd",
                                    format!("cwd `{raw}` is not inside workspace_root: {message}"),
                                )
                            })?;
                        resolved
                    }
                    Some(_) => {
                        return Err(LoopRefusal::invalid(
                            index,
                            "arguments.cwd",
                            "cwd must be a string path",
                        ))
                    }
                };
                let relative = target.strip_prefix(&workspace.files_root).map_err(|_| {
                    LoopRefusal::invalid(
                        index,
                        "arguments.cwd",
                        format!(
                            "cwd `{}` resolves outside the device files root",
                            target.display()
                        ),
                    )
                })?;
                let relative = if relative.as_os_str().is_empty() {
                    ".".to_owned()
                } else {
                    relative.to_string_lossy().into_owned()
                };
                arguments.insert("cwd".to_owned(), Value::String(relative));
            }
            "files.read" | "files.write" | "files.list" | "files.mkdir" => {
                let root_arg = arguments
                    .get("root")
                    .and_then(Value::as_str)
                    .unwrap_or("workspace");
                if root_arg == "shared" && !workspace.shared {
                    return Err(LoopRefusal::invalid(
                        index,
                        "arguments.root",
                        "this action names root \"shared\" but the record's workspace_root is inside the files root; save the repro with a workspace_root inside the shared root or omit root",
                    ));
                }
                if root_arg == "workspace" && workspace.shared {
                    return Err(LoopRefusal::invalid(
                        index,
                        "arguments.root",
                        "this action uses root \"workspace\" but the record's workspace_root is inside the shared root; set root: \"shared\" or save the repro with a workspace_root inside the files root",
                    ));
                }
                let tool_root = if workspace.shared {
                    workspace
                        .shared_root
                        .clone()
                        .expect("a shared workspace has a shared root")
                } else {
                    workspace.files_root.clone()
                };
                let raw = arguments
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let target = if raw.is_empty() {
                    workspace.root.clone()
                } else {
                    resolve_inside(&workspace.root, Path::new(&raw)).map_err(|message| {
                        LoopRefusal::invalid(
                            index,
                            "arguments.path",
                            format!("path `{raw}` is not inside workspace_root: {message}"),
                        )
                    })?
                };
                let relative = target.strip_prefix(&tool_root).map_err(|_| {
                    LoopRefusal::invalid(
                        index,
                        "arguments.path",
                        format!(
                            "path `{raw}` resolves outside this device's files root (or shared root)"
                        ),
                    )
                })?;
                let relative = relative.to_string_lossy().into_owned();
                arguments.insert("path".to_owned(), Value::String(relative));
            }
            _ => {}
        }
        Ok(ReproAction {
            tool: action.tool.clone(),
            arguments,
            expect: action.expect.clone(),
        })
    }
}

impl LoopDriver for DeviceLoopDriver {
    fn preflight(
        &self,
        index: usize,
        action: &ReproAction,
        workspace_root: &str,
    ) -> Result<(), LoopRefusal> {
        self.preflight_inner(index, action, workspace_root)
            .map(|_| ())
    }

    fn execute(&self, action: ReproAction, meta: LoopExecMeta) -> LoopFuture {
        let driver = DeviceLoopDriver {
            server: self.server.clone(),
            auth: self.auth.clone(),
        };
        Box::pin(async move { run_loop_action(&driver, action, meta).await })
    }

    fn globally_stopped(&self) -> bool {
        self.server.operator.control.is_operator_paused()
    }
}

/// The roots a repro works inside: the canonical `workspace_root` and the device roots it belongs
/// to.
struct Workspace {
    root: PathBuf,
    files_root: PathBuf,
    shared_root: Option<PathBuf>,
    shared: bool,
}

/// Resolve `candidate` (absolute, or relative to `root`) to a path inside canonical `root`.
///
/// Existing paths are canonicalized (a symlink that leaves `root` is refused). A path that does
/// not exist yet is resolved through its deepest existing ancestor, so a repro may create files in
/// earlier actions and read them later while preflight still proves containment. `..` components
/// are refused rather than normalized, matching the files capability.
fn resolve_inside(root: &Path, candidate: &Path) -> Result<PathBuf, String> {
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        root.join(candidate)
    };
    if joined
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err("`..` components are not allowed in repro paths".to_owned());
    }
    if let Ok(canonical) = std::fs::canonicalize(&joined) {
        if canonical.starts_with(root) {
            return Ok(canonical);
        }
        return Err(format!("resolves outside {}", root.display()));
    }
    // Not created yet: walk up to the deepest existing ancestor, proving it is inside the root,
    // and append the missing components back.
    let mut prefix = joined.clone();
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(canonical) = std::fs::canonicalize(&prefix) {
            let mut full = canonical;
            for part in suffix.iter().rev() {
                full.push(part);
            }
            if full.starts_with(root) {
                return Ok(full);
            }
            return Err(format!("resolves outside {}", root.display()));
        }
        let parent = prefix.parent().map(Path::to_path_buf);
        let Some(parent) = parent else {
            return Err("cannot be resolved".to_owned());
        };
        let Some(name) = prefix.file_name().map(|name| name.to_os_string()) else {
            return Err("cannot be resolved".to_owned());
        };
        if parent == prefix {
            return Err("cannot be resolved".to_owned());
        }
        suffix.push(name);
        prefix = parent;
    }
}

/// Execute one action under the starting authority, with its own audit pair, through the ordinary
/// tool dispatch. Re-checks permission/schema/paths each time so revoking a tool or the policy mid-
/// loop stops the next action instead of widening access.
async fn run_loop_action(
    driver: &DeviceLoopDriver,
    action: ReproAction,
    meta: LoopExecMeta,
) -> LoopActionResult {
    let normalized = match driver.preflight_inner(0, &action, &meta.workspace_root) {
        Ok(normalized) => normalized,
        Err(refusal) => {
            return LoopActionResult {
                call_ok: false,
                executed_ok: false,
                exit_code: None,
                run_id: None,
                output: String::new(),
                error: Some(format!("{}: {}", refusal.code, refusal.message)),
            }
        }
    };
    let server = &driver.server;
    let auth = &driver.auth;
    let tool = normalized.tool;
    let arguments = normalized.arguments;
    let audit_id = server.next_call_id();
    let started = crate::http::now_ms();
    let trace = format!("loop-{}-it{}-{audit_id}", meta.loop_id, meta.iteration);
    let identity = AuditIdentity {
        tool: Some(tool.as_str()),
        call: Some(trace.as_str()),
        holder_kind: Some(auth.holder_kind),
        holder_id: Some(auth.holder_id.as_str()),
        caller_device_id: auth.caller_device_id.as_deref(),
        credential_kind: Some(auth.credential_kind),
        credential_id: Some(auth.credential_id.as_str()),
        session: None,
        scope: Some(auth.scope),
        task_id: meta.task_id.as_deref(),
        plan_step: None,
        client_id: None,
        client_name: auth.client.as_ref().map(|client| client.name.as_str()),
        client_version: auth
            .client
            .as_ref()
            .and_then(|client| client.version.as_deref()),
        loop_id: Some(meta.loop_id.as_str()),
        started_by: Some(auth.started_by.as_str()),
    };
    let summary = crate::mcp::summarize_args(&tool, &arguments);
    let subject = Some(json!({
        "door": "loop",
        "loop_id": meta.loop_id,
        "started_by": auth.started_by,
    }));
    let begun = server
        .audit_begin_enriched(
            audit_id,
            started,
            &tool,
            "allow",
            Arrival::Loopback,
            None,
            None,
            summary.as_deref(),
            None,
            Some(&trace),
            false,
            &identity,
        )
        .await;
    if !begun {
        return LoopActionResult {
            call_ok: false,
            executed_ok: false,
            exit_code: None,
            run_id: None,
            output: String::new(),
            error: Some("the audit log is not writable; the loop action was not run".to_owned()),
        };
    }
    let result = server
        .invoke(
            &tool,
            arguments,
            false,
            Transport::Local,
            &auth.holder,
            None,
            None,
            None,
            auth.client.as_ref(),
            &trace,
            subject.as_ref(),
            None,
            None,
        )
        .await
        .map(|answer| answer.text);
    let observed = observe_action(&tool, result);
    let ended = crate::http::now_ms();
    let outcome = if observed.call_ok {
        format!("loop {} it {} ok", meta.loop_id, meta.iteration)
    } else {
        format!("loop {} it {} failed", meta.loop_id, meta.iteration)
    };
    let (error_kind, result_word): (Option<&'static str>, &'static str) = if observed.call_ok {
        (None, "ok")
    } else {
        (Some("failed"), "failed")
    };
    server
        .audit_end_enriched(
            audit_id,
            observed.call_ok,
            error_kind,
            Arrival::Loopback,
            None,
            None,
            Some(outcome.as_str()),
            observed.run_id.as_deref(),
            None,
            &identity,
            ended.saturating_sub(started).max(0) as u64,
            result_word,
        )
        .await;
    observed
}

/// Turn one tool result into the bounded observation the `expect` evaluation reads.
fn observe_action(tool: &str, result: Result<String, ToolError>) -> LoopActionResult {
    match result {
        Ok(text) => {
            if tool == "runs.exec" {
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    let exit_code = value
                        .get("exit_code")
                        .and_then(Value::as_i64)
                        .map(|code| code as i32);
                    let run_id = value
                        .get("id")
                        .or_else(|| value.get("run_id"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    let ok = exit_code == Some(0);
                    let stdout = value.get("stdout").and_then(Value::as_str).unwrap_or("");
                    let stderr = value.get("stderr").and_then(Value::as_str).unwrap_or("");
                    return LoopActionResult {
                        call_ok: ok,
                        executed_ok: ok,
                        exit_code,
                        run_id,
                        output: format!("{stdout}\n{stderr}"),
                        error: if ok {
                            None
                        } else {
                            Some(format!("the run did not exit 0 (exit_code={exit_code:?})"))
                        },
                    };
                }
            }
            if tool == "files.read" {
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    if let Some(content) = value.get("content").and_then(Value::as_str) {
                        return LoopActionResult {
                            call_ok: true,
                            executed_ok: true,
                            exit_code: None,
                            run_id: None,
                            output: content.to_owned(),
                            error: None,
                        };
                    }
                }
            }
            LoopActionResult {
                call_ok: true,
                executed_ok: true,
                exit_code: None,
                run_id: None,
                output: text,
                error: None,
            }
        }
        Err(ToolError::ExecutedFailure { message, data }) => {
            let exit_code = data
                .get("exit_code")
                .and_then(Value::as_i64)
                .map(|code| code as i32);
            let run_id = data
                .get("id")
                .or_else(|| data.get("run_id"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let stdout = data.get("stdout").and_then(Value::as_str).unwrap_or("");
            let stderr = data.get("stderr").and_then(Value::as_str).unwrap_or("");
            LoopActionResult {
                call_ok: false,
                executed_ok: false,
                exit_code,
                run_id,
                output: format!("{stdout}\n{stderr}"),
                error: Some(message),
            }
        }
        Err(ToolError::Declined { message, data, .. }) => {
            let data = data.unwrap_or(Value::Null);
            let exit_code = data
                .get("exit_code")
                .and_then(Value::as_i64)
                .map(|code| code as i32);
            let run_id = data
                .get("run_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            LoopActionResult {
                call_ok: false,
                executed_ok: false,
                exit_code,
                run_id,
                output: String::new(),
                error: Some(message),
            }
        }
        Err(ToolError::ArgumentsNamed { message, .. }) => LoopActionResult {
            call_ok: false,
            executed_ok: false,
            exit_code: None,
            run_id: None,
            output: String::new(),
            error: Some(message),
        },
        Err(ToolError::Arguments(message))
        | Err(ToolError::Refused(message))
        | Err(ToolError::Internal(message)) => LoopActionResult {
            call_ok: false,
            executed_ok: false,
            exit_code: None,
            run_id: None,
            output: String::new(),
            error: Some(message),
        },
    }
}

/// `Pin<Box<dyn Future>>` is what [`LoopDriver`] returns; this alias keeps the import honest on
/// toolchains that warn about unused `Future`/`Pin` when the async block is inlined.
#[allow(dead_code)]
fn _future_alias() -> Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async {})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_inside_accepts_relative_and_absolute_children_and_refuses_escapes() {
        let dir = crate::test_support::TempDir::new("loop-runner-paths");
        let root = std::fs::canonicalize(dir.as_ref()).unwrap();
        let sub = root.join("app");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("notes.txt"), "hello").unwrap();

        assert_eq!(
            resolve_inside(&root, Path::new("app/notes.txt")).unwrap(),
            sub.join("notes.txt")
        );
        assert_eq!(
            resolve_inside(&root, &sub.join("notes.txt")).unwrap(),
            sub.join("notes.txt")
        );
        // Missing files under an existing parent still resolve lexically inside the root.
        assert_eq!(
            resolve_inside(&root, Path::new("app/new/file.txt")).unwrap(),
            sub.join("new").join("file.txt")
        );
        assert!(resolve_inside(&root, Path::new("../outside")).is_err());
        assert!(resolve_inside(&root, Path::new("/etc/passwd")).is_err());
    }
}
