//! The terminal capability's tool dispatch: its declared names and their arguments.
//!
//! Split out of `capabilities::terminal` as a pure move; the parent re-exports the dispatch
//! entry points so `capabilities::terminal::{owns, names, call}` keep working.

use super::*;

// ---------------------------------------------------------------------------------------------
// The declaration's implementation: the device side of `summrise_core::capabilities::terminal`.
// ---------------------------------------------------------------------------------------------

use base64::Engine as _;
use serde_json::{json, Map, Value};

use crate::mcp::{parse, ToolError, BASE64};

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    summrise_core::capabilities::terminal::CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    summrise_core::capabilities::terminal::CAPABILITY
        .tools
        .iter()
        .map(|tool| tool.name)
}

/// Run one of this capability's tools against the session registry.
///
/// `holder` is the door the call arrived through. It is derived once by the MCP path and is the
/// author of everything this capability writes on the caller's behalf: the session's holder at
/// create, and the goal's author whenever a goal is set.
#[cfg(test)]
pub async fn call(
    terminal: &PtyRegistry,
    holder: &Holder,
    task: Option<&summrise_core::TaskId>,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<String, ToolError> {
    call_traced(terminal, holder, task, tool, arguments, "", None, None).await
}

/// The call path's entry: the same capability, with the call's trace and journal subject so a
/// `task.session` close event from the MCP `terminal.close` tool joins its audit/event pair.
pub(crate) async fn call_traced(
    terminal: &PtyRegistry,
    holder: &Holder,
    task: Option<&summrise_core::TaskId>,
    tool: &str,
    arguments: Map<String, Value>,
    trace: &str,
    subject: Option<&Value>,
    control: Option<&crate::remote::CallControl>,
) -> Result<String, ToolError> {
    let trace = (!trace.is_empty()).then_some(trace);
    match tool {
        "terminal.create" => {
            let arguments: PtyCreateArgs = parse(arguments, tool)?;
            let (kind, target) = create_target(&arguments, tool)?;
            let label = target
                .label()
                .map_err(|error| goal_or_refused(tool, error))?;
            let id = terminal
                .create_in_task(
                    holder.clone(),
                    task,
                    arguments.goal.as_deref(),
                    target,
                    arguments.rows.unwrap_or(DEFAULT_ROWS),
                    arguments.cols.unwrap_or(DEFAULT_COLS),
                )
                .await
                .map_err(|error| goal_or_refused(tool, error))?;
            Ok(json!({
                "id": id.as_str(),
                "kind": kind.as_str(),
                "shell": label,
            })
            .to_string())
        }
        "terminal.write" => {
            let arguments: PtyWriteArgs = parse(arguments, tool)?;
            let id = session_id(tool, &arguments.id)?;
            require_owner(terminal, &id, holder, task)
                .map_err(|error| session_refused(tool, error))?;
            let written = terminal
                .write(&id, arguments.data.as_bytes())
                .await
                .map_err(|error| session_refused(tool, error))?;
            Ok(json!({ "written": written }).to_string())
        }
        "terminal.read" => {
            let arguments: PtyReadArgs = parse(arguments, tool)?;
            let id = session_id(tool, &arguments.id)?;
            require_owner(terminal, &id, holder, task)
                .map_err(|error| session_refused(tool, error))?;
            let wait = Duration::from_millis(arguments.wait_ms.unwrap_or(0).min(30_000));
            let limit = match arguments.limit {
                Some(0) => {
                    return Err(ToolError::Arguments(format!(
                        "{tool}: limit is a byte count and must be at least 1"
                    )));
                }
                Some(limit) => Some(usize::try_from(limit).unwrap_or(usize::MAX)),
                None => None,
            };
            let answer = if wait.is_zero() {
                terminal
                    .read_wait_with_limit(&id, arguments.cursor.unwrap_or(0), wait, limit)
                    .await
                    .map_err(|error| session_refused(tool, error))?
            } else {
                match control {
                    Some(control) => {
                        // A long-poll read has no side effect to undo: cancellation wakes the
                        // wait promptly and returns the same structured cancelled answer as the
                        // other controlled capabilities (audit end kind `cancelled`, in-flight
                        // entry dropped), leaving the session and its cursor unchanged.
                        let read = terminal.read_wait_with_limit(
                            &id,
                            arguments.cursor.unwrap_or(0),
                            wait,
                            limit,
                        );
                        tokio::select! {
                            biased;
                            _ = control.cancelled() => {
                                let reason = control
                                    .reason()
                                    .unwrap_or(crate::remote::CancelReason::CallerCancelled);
                                let code = reason.code();
                                return Err(ToolError::Declined {
                                    kind: if code == "timeout" { "timeout" } else { "cancelled" },
                                    message: format!(
                                        "{tool}: the wait was cancelled before output arrived; the session is unchanged ({})",
                                        reason.cause()
                                    ),
                                    data: Some(json!({
                                        "code": code,
                                        "cause": reason.cause(),
                                        "may_have_run": false,
                                        "cancelled": true,
                                    })),
                                });
                            }
                            answer = read => answer.map_err(|error| session_refused(tool, error))?,
                        }
                    }
                    None => terminal
                        .read_wait_with_limit(&id, arguments.cursor.unwrap_or(0), wait, limit)
                        .await
                        .map_err(|error| session_refused(tool, error))?,
                }
            };
            Ok(json!({
                "data": String::from_utf8_lossy(&answer.data),
                "data_base64": BASE64.encode(&answer.data),
                "cursor": answer.cursor,
                "alive": answer.alive,
                "exit_code": answer.end.exit_code,
                "signal": answer.end.signal,
            })
            .to_string())
        }
        "terminal.resize" => {
            let arguments: PtyResizeArgs = parse(arguments, tool)?;
            let id = session_id(tool, &arguments.id)?;
            require_owner(terminal, &id, holder, task)
                .map_err(|error| session_refused(tool, error))?;
            terminal
                .resize(&id, arguments.rows, arguments.cols)
                .await
                .map_err(|error| session_refused(tool, error))?;
            Ok(json!({
                "resized": true,
                "rows": arguments.rows,
                "cols": arguments.cols,
            })
            .to_string())
        }
        "terminal.close" => {
            let arguments: PtyIdArgs = parse(arguments, tool)?;
            let id = session_id(tool, &arguments.id)?;
            require_owner(terminal, &id, holder, task)
                .map_err(|error| session_refused(tool, error))?;
            let _ = (trace, subject);
            let txn_aborted = terminal
                .close_with_txn_quiet(&id)
                .await
                .map_err(|error| session_refused(tool, error))?;
            Ok(json!({
                "closed": true,
                "txn_aborted": txn_aborted.map(|txn| txn.as_str().to_owned()),
            })
            .to_string())
        }
        "terminal.list" => {
            let sessions: Vec<Value> = terminal
                .list()
                .iter()
                .map(|session| {
                    let mut row = json!({
                        "id": session.id.as_str(),
                        "kind": session.kind.as_str(),
                        "started_at_ms": session.started_at_ms,
                        "holder": holder_json(&session.holder),
                        "owner_label": owner_label(&session.holder),
                        "goal": session.goal.as_ref().map(goal_json),
                    });
                    // A session created under a Task names it (D14); an unattributed session
                    // keeps the exact six-field row it always had.
                    if let Some(task_id) = &session.task_id {
                        row["task_id"] = json!(task_id);
                    }
                    row
                })
                .collect();
            Ok(Value::Array(sessions).to_string())
        }
        "terminal.goal" => {
            let arguments: GoalArgs = parse(arguments, tool)?;
            let (id, text) = goal_arguments(&arguments, tool)?;
            let goal = terminal
                .set_goal(&id, text, holder, now_ms())
                .map_err(|error| goal_or_refused(tool, error))?;
            Ok(json!({
                "id": arguments.id,
                "goal": goal.as_ref().map(goal_json),
            })
            .to_string())
        }
        "terminal.screen" => {
            let arguments: ScreenArgs = parse(arguments, tool)?;
            let id = session_id(tool, &arguments.id)?;
            require_owner(terminal, &id, holder, task)
                .map_err(|error| session_refused(tool, error))?;
            let lines = arguments
                .lines
                .unwrap_or(DEFAULT_SCREEN_LINES)
                .min(MAX_SCREEN_LINES);
            let text = terminal
                .screen(&id, lines)
                .map_err(|error| session_refused(tool, error))?;
            Ok(json!({
                "id": arguments.id,
                "text": text,
                "lines": text.lines().count(),
            })
            .to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the terminal capability does not declare this tool"
        ))),
    }
}

fn refused(tool: &str, error: impl std::fmt::Display) -> ToolError {
    ToolError::Refused(format!("{tool}: {error}"))
}

/// The ownership refusal (O9): a session belongs to its holder alone.
///
/// The gate refuses a foreign session before transaction resolution (`session_not_owned`, not
/// `txn_required`); this is the same rule for a caller that reaches the capability directly (an
/// in-process panel path or a unit-level call). An unknown id stays [`PtyError::UnknownSession`].
fn require_owner(
    terminal: &PtyRegistry,
    id: &SessionId,
    holder: &Holder,
    task: Option<&summrise_core::TaskId>,
) -> Result<(), PtyError> {
    match terminal.holder_of(id) {
        // The local AI (`install`) never operates a session the operator holds (`panel`), even
        // though both are owner-side doors under the local session rule: an operator takeover or
        // a partial handback leaves sessions with `panel` and the AI must not reach them.
        Some(owner)
            if may_operate_session(&owner, holder)
                && !(owner == Holder::panel() && *holder == Holder::install()) =>
        {
            Ok(())
        }
        // F3a: the operator's own doors may operate a session attributed to a task even when the
        // task's AI holder opened it: page calls are exempt from the AI pause and the operator may
        // close/operate the task's sessions while paused (the scope gate already checked task
        // pause/handover ownership before this capability ran).
        Some(_)
            if matches!(
                holder.kind,
                summrise_core::HolderKind::Panel | summrise_core::HolderKind::Console
            ) && terminal.task_of(id).is_some() =>
        {
            Ok(())
        }
        // Task ownership extends the legacy session-holder rule only for the operator: a session
        // attributed to the task this call is bound to is operable by the operator's own doors
        // even when the AI holder opened it. The AI (or any non-operator) never operates a
        // session the operator holds — e.g. after a partial handback where the task resumed but
        // an unselected session stayed with `panel`.
        Some(owner)
            if task.is_some()
                && terminal.task_of(id).as_deref() == task.map(|task| task.as_str())
                && (matches!(
                    holder.kind,
                    summrise_core::HolderKind::Panel | summrise_core::HolderKind::Console
                ) || !owner.is_owner_door()) =>
        {
            Ok(())
        }
        Some(_) => Err(PtyError::NotOwner {
            id: id.as_str().to_owned(),
        }),
        None => Err(PtyError::UnknownSession {
            id: id.as_str().to_owned(),
        }),
    }
}

/// A capability refusal with the closed kind the audit and the client both name: ownership is
/// `session_not_owned`; everything else keeps the capability's `refused` kind.
fn session_refused(tool: &str, error: PtyError) -> ToolError {
    match error {
        PtyError::NotOwner { .. } => ToolError::Declined {
            kind: "session_not_owned",
            message: format!("{tool}: session_not_owned: {error}"),
            data: None,
        },
        other => refused(tool, other),
    }
}

/// A refusal from a goal-writing path.
///
/// A text that is not one sentence is the caller's argument, not a device refusal, so it is
/// answered as `Arguments` (the same code a schema violation gets). Everything else — the writer
/// rule, an unknown session — is the capability's refusal.
fn goal_or_refused(tool: &str, error: PtyError) -> ToolError {
    match error {
        PtyError::Goal(error) => ToolError::Arguments(format!("{tool}: {error}")),
        // I2: a writer-rule refusal is a **decline**, not an untyped capability failure. The kind
        // is a closed name, so the audit's `error_kind` and the live event's `call.denied` reason
        // say `not_goal_writer` rather than `refused`, and a reader can group it without prose.
        PtyError::NotGoalWriter { .. } => ToolError::Declined {
            kind: "not_goal_writer",
            message: format!("{tool}: {error}"),
            data: None,
        },
        other => refused(tool, other),
    }
}

/// One holder as `terminal.list`, `terminal.goal` and receipts answer it.
///
/// Legacy doors keep their exact `{kind, token_id}` object (the wire shape existing readers and
/// tests pin). A hostless page or direct fleet-token holder adds `holder_id` (the stable O9
/// identity) and `caller_device_id`; its `token_id` stays label-friendly (the real token record
/// id for a fleet token, the stable page holder id for a page), never a secret. Page slice 4
/// recognises its own remote sessions by `kind == "page" && holder_id == page:<this>:<tab>`.
pub(crate) fn holder_json(holder: &Holder) -> Value {
    let hostless = holder.kind == HolderKind::Page || holder.caller_device_id().is_some();
    let wire_token_id: Option<&str> = match holder.kind {
        HolderKind::Page => holder.token_id.as_deref(),
        HolderKind::Token if holder.caller_device_id().is_some() => holder.token_record_id(),
        _ => holder.token_id.as_deref(),
    };
    let mut object = Map::new();
    object.insert("kind".to_owned(), json!(holder.kind.as_str()));
    object.insert("token_id".to_owned(), json!(wire_token_id));
    if hostless {
        object.insert("holder_id".to_owned(), json!(holder.identity()));
        if let Some(caller) = holder.caller_device_id() {
            object.insert("caller_device_id".to_owned(), json!(caller));
        }
    }
    Value::Object(object)
}

/// A short person-readable owner label for `terminal.list` (never a secret).
///
/// The holder object already carries the structured facts; this is the one-line label a row can
/// print without re-deriving words. Legacy holders keep the page's existing wording.
pub(crate) fn owner_label(holder: &Holder) -> String {
    let short = |id: &str| -> String {
        if id.chars().count() > 8 {
            id.chars().take(8).collect()
        } else {
            id.to_owned()
        }
    };
    match holder.kind {
        HolderKind::Install => "the install door".to_owned(),
        HolderKind::Panel => "the panel".to_owned(),
        HolderKind::Console => "the console operator".to_owned(),
        HolderKind::Token => match holder.caller_device_id() {
            Some(caller) => format!(
                "token {} from {}",
                short(holder.token_record_id().unwrap_or("unknown")),
                short(caller)
            ),
            None => match holder.token_record_id() {
                Some(id) => format!("token {id}"),
                None => "a client token".to_owned(),
            },
        },
        HolderKind::Grant => "a console grant".to_owned(),
        HolderKind::Mesh => "a mesh peer".to_owned(),
        HolderKind::Page => match holder.caller_device_id() {
            Some(caller) => format!("a page on {}", short(caller)),
            None => "a page".to_owned(),
        },
    }
}

/// One goal as `terminal.list` and `terminal.goal` answer it: the sentence, its author, its time.
pub(crate) fn goal_json(goal: &Goal) -> Value {
    json!({
        "text": goal.text(),
        "by": holder_json(goal.by()),
        "at_ms": goal.at_ms(),
    })
}

fn reject_serial_framing(arguments: &PtyCreateArgs, name: &str) -> Result<(), ToolError> {
    if arguments.baud.is_some()
        || arguments.parity.is_some()
        || arguments.data_bits.is_some()
        || arguments.stop_bits.is_some()
    {
        return Err(ToolError::Arguments(format!(
            "{name}: baud, parity, data_bits and stop_bits are for kind serial"
        )));
    }
    Ok(())
}

/// The argument validation of `terminal.create` and `terminal.goal` that happens before the
/// capability touches a session: the declared shape is checked by the MCP schema preflight, and
/// these are the capability's own cross-field and sentence rules. The MCP auto-task path runs
/// this before it creates a task, so a schema-valid but semantically malformed call leaves no
/// auto task, no `task.started` and no attached session; the same helpers then do the work in the
/// capability, so there is one copy of each rule.
pub(crate) fn validate_arguments(
    tool: &str,
    arguments: &Map<String, Value>,
) -> Result<(), ToolError> {
    match tool {
        "terminal.create" => {
            let parsed: PtyCreateArgs = parse(arguments.clone(), tool)?;
            let _ = create_target(&parsed, tool)?;
            if let Some(goal) = parsed.goal.as_deref() {
                summrise_core::validate_goal(goal)
                    .map_err(|error| ToolError::Arguments(format!("{tool}: {error}")))?;
            }
            Ok(())
        }
        "terminal.goal" => {
            let parsed: GoalArgs = parse(arguments.clone(), tool)?;
            let _ = goal_text(&parsed, tool)?;
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Parse the kind and build the typed create target for `terminal.create`: the cross-field rules
/// (which fields belong to pty/ssh/serial, required ssh fields, serial framing) live here once.
fn create_target<'a>(
    arguments: &'a PtyCreateArgs,
    tool: &str,
) -> Result<(Kind, CreateTarget<'a>), ToolError> {
    let kind = Kind::parse(&arguments.kind).map_err(|error| refused(tool, error))?;
    let target = match kind {
        Kind::Pty => {
            reject_serial_framing(arguments, tool)?;
            if arguments.host.is_some()
                || arguments.port.is_some()
                || arguments.user.is_some()
                || arguments.auth.is_some()
                || arguments.host_key.is_some()
            {
                return Err(ToolError::Arguments(format!(
                    "{tool}: kind pty takes shell, rows and cols; host, port, user, auth and host_key are for kind ssh"
                )));
            }
            CreateTarget::Pty {
                shell: arguments.shell.as_deref(),
            }
        }
        Kind::Ssh => {
            reject_serial_framing(arguments, tool)?;
            if arguments.shell.is_some() {
                return Err(ToolError::Arguments(format!(
                    "{tool}: kind ssh takes host, port, user, auth and optional host_key; shell is for kind pty"
                )));
            }
            let required = |field: &str| {
                ToolError::Arguments(format!("{tool}: {field} is required when kind is ssh"))
            };
            let host = arguments.host.as_deref().ok_or_else(|| required("host"))?;
            let port = match arguments.port.as_ref() {
                Some(PortArg::Ssh(port)) => *port,
                Some(PortArg::Serial(_)) => {
                    return Err(ToolError::Arguments(format!(
                        "{tool}: kind ssh names its TCP port as a number, not a port path"
                    )));
                }
                None => return Err(required("port")),
            };
            let user = arguments.user.as_deref().ok_or_else(|| required("user"))?;
            let auth = arguments.auth.as_ref().ok_or_else(|| required("auth"))?;
            CreateTarget::Ssh(SshTarget {
                host,
                port,
                user,
                auth,
                host_key: arguments.host_key.as_deref(),
            })
        }
        Kind::Serial => {
            if arguments.shell.is_some()
                || arguments.host.is_some()
                || arguments.user.is_some()
                || arguments.auth.is_some()
                || arguments.host_key.is_some()
            {
                return Err(ToolError::Arguments(format!(
                    "{tool}: kind serial takes port and optional baud, parity, data_bits and stop_bits; shell, host, user, auth and host_key are for kind pty or ssh"
                )));
            }
            let port = match arguments.port.as_ref() {
                Some(PortArg::Serial(port)) if !port.is_empty() => port.as_str(),
                Some(PortArg::Serial(_)) => {
                    return Err(ToolError::Arguments(format!(
                        "{tool}: kind serial needs a non-empty port path"
                    )));
                }
                Some(PortArg::Ssh(_)) => {
                    return Err(ToolError::Arguments(format!(
                        "{tool}: kind serial names an OS port path as a string, not a TCP port number"
                    )));
                }
                None => {
                    return Err(ToolError::Arguments(format!(
                        "{tool}: port is required when kind is serial; it names the OS port, e.g. COM3 or /dev/ttyUSB0"
                    )));
                }
            };
            let parity = Parity::parse(arguments.parity.as_deref().unwrap_or("none"))
                .map_err(|error| refused(tool, error))?;
            CreateTarget::Serial(SerialTarget {
                baud: arguments.baud.unwrap_or(DEFAULT_BAUD),
                parity,
                data_bits: arguments.data_bits.unwrap_or(DEFAULT_DATA_BITS),
                stop_bits: arguments.stop_bits.unwrap_or(DEFAULT_STOP_BITS),
                ..SerialTarget::new(port)
            })
        }
    };
    Ok((kind, target))
}

/// Parse the session id and resolve the goal sentence for `terminal.goal`, enforcing the
/// action/goal and one-sentence rules before the registry is touched.
fn goal_arguments<'a>(
    arguments: &'a GoalArgs,
    tool: &str,
) -> Result<(SessionId, Option<&'a str>), ToolError> {
    let id = session_id(tool, &arguments.id)?;
    let text = goal_text(arguments, tool)?;
    Ok((id, text))
}

/// The `terminal.goal` action/goal rule and one-sentence check; the session id shape and owner
/// checks stay capability refusals after dispatch.
fn goal_text<'a>(arguments: &'a GoalArgs, tool: &str) -> Result<Option<&'a str>, ToolError> {
    let text = match arguments.action.as_str() {
        "set" => {
            let goal = arguments.goal.as_deref().ok_or_else(|| {
                ToolError::Arguments(format!(
                    "{tool}: goal is required when action is set; it is one sentence saying \
                     what the session is for"
                ))
            })?;
            summrise_core::validate_goal(goal)
                .map_err(|error| ToolError::Arguments(format!("{tool}: {error}")))?;
            Some(goal)
        }
        "clear" => {
            if arguments.goal.is_some() {
                return Err(ToolError::Arguments(format!(
                    "{tool}: action clear takes no goal; it removes the one the session has"
                )));
            }
            None
        }
        other => {
            return Err(ToolError::Arguments(format!(
                "{tool}: action must be \"set\" or \"clear\", not {other:?}"
            )))
        }
    };
    Ok(text)
}

fn session_id(tool: &str, text: &str) -> Result<SessionId, ToolError> {
    SessionId::parse(text).ok_or_else(|| {
        ToolError::Refused(format!(
            "{tool}: the id is not a session id; use one terminal.list returned"
        ))
    })
}

/// The arguments `terminal.create` takes; only the kind is required, because every other field has
/// a platform default.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PtyCreateArgs {
    kind: String,
    /// The local program for `kind: "pty"`.
    shell: Option<String>,
    /// The remote target for `kind: "ssh"`.
    host: Option<String>,
    /// The remote TCP port for `kind: "ssh"`, or the OS port path for `kind: "serial"`.
    port: Option<PortArg>,
    user: Option<String>,
    auth: Option<ssh::Auth>,
    host_key: Option<String>,
    /// The serial framing; all optional, default 115200 8N1.
    baud: Option<u32>,
    parity: Option<String>,
    data_bits: Option<u8>,
    stop_bits: Option<u8>,
    rows: Option<u16>,
    cols: Option<u16>,
    /// The sentence the creator declares the session is for; absent means no goal.
    goal: Option<String>,
}

/// The arguments `terminal.goal` takes: the session, and what to do to its goal.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct GoalArgs {
    id: String,
    /// `"set"` writes `goal`; `"clear"` removes the sentence and takes no `goal`.
    action: String,
    /// The sentence to write; required for `"set"` and forbidden for `"clear"`.
    goal: Option<String>,
}

/// The `port` a create names: a TCP port for SSH, a path for serial.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(untagged)]
enum PortArg {
    /// `kind: "ssh"` names a TCP port by number.
    Ssh(u16),
    /// `kind: "serial"` names an OS port path, e.g. `COM3` or `/dev/ttyUSB0`.
    Serial(String),
}

/// The arguments `terminal.write` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PtyWriteArgs {
    id: String,
    data: String,
}

/// The arguments `terminal.read` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PtyReadArgs {
    id: String,
    cursor: Option<u64>,
    /// How long to park when the cursor is already at the end. Absent means answer now; the device
    /// caps the wait so a client cannot hold a connection for arbitrary time.
    wait_ms: Option<u64>,
    /// The most bytes this page may carry. Absent means the whole retained tail; zero is refused.
    limit: Option<u64>,
}

/// The arguments `terminal.resize` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PtyResizeArgs {
    id: String,
    rows: u16,
    cols: u16,
}

/// The arguments `terminal.close` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PtyIdArgs {
    id: String,
}

/// The arguments `terminal.screen` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ScreenArgs {
    id: String,
    lines: Option<usize>,
}
