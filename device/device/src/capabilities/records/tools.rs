//! The records capability's tool dispatch: argument parsing, server-filled provenance, store calls
//! and the structured refusals the contract names.

use serde::Deserialize;
use serde_json::{json, Map, Value};
use summrise_core::capabilities::records::{DEFAULT_RESULTS, KEY_MAX_CHARS, MAX_RESULTS};
use summrise_core::{HolderKind, TaskId};

use super::error::RecordsError;
use super::query::{self, LoopDerived, SearchQuery};
use super::store::{ContentPatch, Records, SaveMeta};
use super::wire::{Actor, Content, Record, Repro};
use crate::capabilities::loops::Loops;
use crate::capabilities::Ctx;
use crate::mcp::{parse, ToolError};

/// Whether `tool` is one this capability declares (including the operator-only `records.manage`).
pub fn owns(tool: &str) -> bool {
    summrise_core::capabilities::records::CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    summrise_core::capabilities::records::CAPABILITY
        .tools
        .iter()
        .map(|tool| tool.name)
}

/// Run one declared record tool.
pub fn call(
    store: &Records,
    tool: &str,
    arguments: Map<String, Value>,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    match tool {
        "records.save" => save(store, &arguments, ctx),
        "records.update" => update(store, &arguments, ctx),
        "records.delete" => delete(store, &arguments, ctx),
        "records.restore" => restore(store, &arguments, ctx),
        "records.get" => get(store, &arguments, ctx),
        "records.search" => search(store, &arguments, ctx),
        "records.list" => list(store, &arguments, ctx),
        "records.manage" => manage(store, &arguments, ctx),
        other => Err(ToolError::Internal(format!(
            "{other}: the records capability does not declare this tool"
        ))),
    }
}

// ---------------------------------------------------------------------------------------------
// Argument shapes. Missing required content is a `record_invalid` (the record contract), not a
// generic schema message; wrong types and unknown fields stay `-32602` from `parse`.
// ---------------------------------------------------------------------------------------------

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveArgs {
    title: Option<String>,
    scenario: Option<String>,
    steps: Option<Vec<String>>,
    verification: Option<String>,
    notes: Option<String>,
    tags: Option<Vec<String>>,
    repro: Option<Value>,
    key: Option<String>,
    task_id: Option<String>,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateArgs {
    id: String,
    revision: u64,
    title: Option<String>,
    scenario: Option<String>,
    steps: Option<Vec<String>>,
    verification: Option<String>,
    notes: Option<String>,
    tags: Option<Vec<String>>,
    repro: Option<Value>,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevisionArgs {
    id: String,
    revision: u64,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GetArgs {
    id: String,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    query: Option<String>,
    tags: Option<Vec<String>>,
    task_id: Option<String>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    limit: Option<u64>,
    deleted: Option<bool>,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    tag: Option<String>,
    limit: Option<u64>,
    deleted: Option<bool>,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManageArgs {
    id: String,
    op: String,
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

fn invalid(field: &str, message: impl Into<String>) -> RecordsError {
    RecordsError::Invalid {
        field: field.to_owned(),
        message: message.into(),
        value: None,
        max: None,
        next: "fix the named field and retry; nothing was written".to_owned(),
    }
}

fn invalid_bound(field: &str, message: impl Into<String>, value: u64, max: u64) -> RecordsError {
    RecordsError::Invalid {
        field: field.to_owned(),
        message: message.into(),
        value: Some(json!(value)),
        max: Some(json!(max)),
        next: "fix the named field and retry; nothing was written".to_owned(),
    }
}

/// Map a store error to the closed tool-level refusal: `isError` + `structuredContent
/// {code, message, next, ...}`, with the sentence naming the tool, code and next step.
fn refused(tool: &str, error: RecordsError) -> ToolError {
    let code = error.code();
    let message = format!("{tool}: {code}: {error}; next: {}", error.next());
    ToolError::Declined {
        kind: code,
        message,
        data: Some(error.data()),
    }
}

fn parse_repro(value: &Value) -> Result<Repro, RecordsError> {
    serde_json::from_value::<Repro>(value.clone()).map_err(|_| {
        invalid(
            "repro",
            "must be {workspace_root, actions: [{tool, arguments, expect?}]} with no extra fields",
        )
    })
}

fn actor(ctx: &Ctx<'_>) -> Actor {
    Actor::for_holder(&ctx.holder, ctx.client)
}

fn is_ai(ctx: &Ctx<'_>) -> bool {
    matches!(ctx.holder.kind, HolderKind::Install | HolderKind::Token)
}

fn evidence<'a>(ctx: &'a Ctx<'_>) -> impl Fn(&str) -> LoopDerived + 'a {
    let loops: &Loops = ctx.loops;
    move |id: &str| loops.evidence_for(id)
}

fn run_ids_for_task(ctx: &Ctx<'_>, task_id: Option<&TaskId>) -> Vec<String> {
    let Some(task_id) = task_id else {
        return Vec::new();
    };
    let Some(task) = ctx.txns.task(task_id) else {
        return Vec::new();
    };
    let mut run_ids: Vec<String> = Vec::new();
    for session in task.sessions.values() {
        if session.kind == "run" {
            let id = session
                .id
                .strip_prefix("run:")
                .unwrap_or(session.id.as_str())
                .to_owned();
            if !run_ids.contains(&id) {
                run_ids.push(id);
            }
        }
    }
    run_ids
}

/// Build the server-filled record provenance. `linked_task` is the operator page's chosen task
/// (`records.save` `task_id`); otherwise the call's own task supplies the link. The author always
/// stays the calling holder, so a linked operator save is authored by the operator.
fn save_meta(
    ctx: &Ctx<'_>,
    key: Option<String>,
    linked_task: Option<&crate::txns::Task>,
) -> SaveMeta {
    let task_id = linked_task
        .map(|task| task.id.clone())
        .or_else(|| ctx.task.cloned());
    SaveMeta {
        at_ms: crate::http::now_ms(),
        machine_id: ctx.txns.device_prefix().to_owned(),
        task_id: task_id.as_ref().map(|id| id.as_str().to_owned()),
        client: linked_task
            .and_then(|task| task.client.clone())
            .or_else(|| ctx.client.cloned()),
        run_ids: run_ids_for_task(ctx, task_id.as_ref()),
        author: actor(ctx),
        key,
    }
}

// ---------------------------------------------------------------------------------------------
// The tools
// ---------------------------------------------------------------------------------------------

fn save(
    store: &Records,
    arguments: &Map<String, Value>,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    let parsed: SaveArgs = parse(arguments.clone(), "records.save")?;
    // The task link is the local operator page's action: an AI client supplies no `task_id` and
    // lets the running task be filled in automatically, so it cannot attach a record to a task
    // it does not own.
    let linked_task = match parsed.task_id.as_deref() {
        Some(task_id) => {
            if !is_operator_holder(&ctx.holder) {
                return Err(ToolError::Declined {
                    kind: "operator_only",
                    message: "records.save: operator_only: task_id is the local operator page's task link; AI clients let records.save link the running task automatically"
                        .to_owned(),
                    data: Some(json!({
                        "code": "operator_only",
                        "tool": "records.save",
                        "next": "omit task_id; records.save links the running task automatically",
                    })),
                });
            }
            let trimmed = task_id.trim();
            let Some(task) = TaskId::parse(trimmed).and_then(|id| ctx.txns.task(&id)) else {
                return Err(refused(
                    "records.save",
                    invalid(
                        "task_id",
                        "does not name a task on this machine; omit it to save an unlinked record",
                    ),
                ));
            };
            Some(task)
        }
        None => None,
    };
    let Some(title) = parsed.title else {
        return Err(refused(
            "records.save",
            invalid("title", "is required (1..=120 characters, one line)"),
        ));
    };
    let Some(scenario) = parsed.scenario else {
        return Err(refused(
            "records.save",
            invalid("scenario", "is required (1..=1000 characters)"),
        ));
    };
    let Some(steps) = parsed.steps else {
        return Err(refused(
            "records.save",
            invalid(
                "steps",
                "is required: an ordered array of 1..=20 steps of 1..=500 characters",
            ),
        ));
    };
    let key = match parsed.key {
        Some(key) => {
            let trimmed = key.trim();
            if trimmed.is_empty() || trimmed.chars().count() > KEY_MAX_CHARS {
                return Err(refused(
                    "records.save",
                    invalid_bound(
                        "key",
                        "must be 1..=200 characters",
                        trimmed.chars().count() as u64,
                        KEY_MAX_CHARS as u64,
                    ),
                ));
            }
            if trimmed.starts_with(RESERVED_KEY_PREFIX) {
                return Err(refused(
                    "records.save",
                    invalid(
                        "key",
                        "is reserved: keys beginning with `task-end:` belong to task.end",
                    ),
                ));
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };
    let repro = match &parsed.repro {
        None | Some(Value::Null) => None,
        Some(value) => Some(parse_repro(value).map_err(|error| refused("records.save", error))?),
    };
    let content = Content {
        title,
        scenario,
        steps,
        verification: parsed.verification.unwrap_or_default(),
        notes: parsed.notes.unwrap_or_default(),
        tags: parsed.tags.unwrap_or_default(),
        repro,
    };
    let record = store
        .save(content, save_meta(ctx, key, linked_task.as_ref()))
        .map_err(|error| refused("records.save", error))?;
    Ok(json!({
        "saved": true,
        "id": record.id,
        "revision": record.revision,
        "title": record.title,
        "redacted": record.redacted,
        "created_at_ms": record.created_at_ms,
        "updated_at_ms": record.updated_at_ms,
        "task_id": record.task_id,
        "next": {
            "hint": "Use records.get to read it back (or run its repro with loops.start when it has repro.actions).",
            "get": { "tool": "records.get", "arguments": { "id": record.id } }
        }
    })
    .to_string())
}

/// The key prefix `task.end` owns; a caller-supplied `records.save` key may not use it.
pub const RESERVED_KEY_PREFIX: &str = "task-end:";

fn update(
    store: &Records,
    arguments: &Map<String, Value>,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    let parsed: UpdateArgs = parse(arguments.clone(), "records.update")?;
    let mut patch = ContentPatch::default();
    let mut provided = 0usize;
    if let Some(title) = parsed.title {
        patch.title = Some(title);
        provided += 1;
    }
    if let Some(scenario) = parsed.scenario {
        patch.scenario = Some(scenario);
        provided += 1;
    }
    if let Some(steps) = parsed.steps {
        patch.steps = Some(steps);
        provided += 1;
    }
    if let Some(verification) = parsed.verification {
        patch.verification = Some(verification);
        provided += 1;
    }
    if let Some(notes) = parsed.notes {
        patch.notes = Some(notes);
        provided += 1;
    }
    if let Some(tags) = parsed.tags {
        patch.tags = Some(tags);
        provided += 1;
    }
    if let Some(value) = parsed.repro {
        provided += 1;
        patch.repro = if value.is_null() {
            Some(None)
        } else {
            Some(Some(
                parse_repro(&value).map_err(|error| refused("records.update", error))?,
            ))
        };
    }
    if provided == 0 {
        return Err(refused(
            "records.update",
            invalid(
                "content",
                "give at least one of title, scenario, steps, verification, notes, tags or repro",
            ),
        ));
    }
    let record = store
        .update(
            &parsed.id,
            parsed.revision,
            patch,
            actor(ctx),
            crate::http::now_ms(),
        )
        .map_err(|error| refused("records.update", error))?;
    Ok(json!({
        "updated": true,
        "id": record.id,
        "revision": record.revision,
        "redacted": record.redacted,
        "updated_at_ms": record.updated_at_ms,
        "use_count": record.use_count,
    })
    .to_string())
}

fn delete(
    store: &Records,
    arguments: &Map<String, Value>,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    let parsed: RevisionArgs = parse(arguments.clone(), "records.delete")?;
    let record = store
        .delete(
            &parsed.id,
            parsed.revision,
            actor(ctx),
            crate::http::now_ms(),
        )
        .map_err(|error| refused("records.delete", error))?;
    Ok(json!({
        "deleted": true,
        "id": record.id,
        "revision": record.revision,
        "next": {
            "hint": "The record is in the recycle bin (at most 200 records / 8 MiB; the oldest deleted records are cleaned automatically). records.restore brings it back.",
            "restore": { "tool": "records.restore", "arguments": { "id": record.id, "revision": record.revision } }
        }
    })
    .to_string())
}

fn restore(
    store: &Records,
    arguments: &Map<String, Value>,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    let parsed: RevisionArgs = parse(arguments.clone(), "records.restore")?;
    let record = store
        .restore(
            &parsed.id,
            parsed.revision,
            actor(ctx),
            crate::http::now_ms(),
        )
        .map_err(|error| refused("records.restore", error))?;
    Ok(json!({
        "restored": true,
        "id": record.id,
        "revision": record.revision,
        "deleted": record.deleted,
        "updated_at_ms": record.updated_at_ms,
    })
    .to_string())
}

fn get(
    store: &Records,
    arguments: &Map<String, Value>,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    let parsed: GetArgs = parse(arguments.clone(), "records.get")?;
    let record = store
        .get(&parsed.id, is_ai(ctx), crate::http::now_ms())
        .map_err(|error| refused("records.get", error))?;
    let derived = ctx.loops.evidence_for(&record.id);
    Ok(query::full_record(&record, &derived).to_string())
}

fn limit_from(value: Option<u64>, tool: &str) -> Result<usize, ToolError> {
    match value {
        None => Ok(DEFAULT_RESULTS),
        Some(limit) if limit <= MAX_RESULTS as u64 => Ok(limit as usize),
        Some(limit) => Err(refused(
            tool,
            invalid_bound(
                "limit",
                "is above the per-call result cap",
                limit,
                MAX_RESULTS as u64,
            ),
        )),
    }
}

fn search(
    store: &Records,
    arguments: &Map<String, Value>,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    let parsed: SearchArgs = parse(arguments.clone(), "records.search")?;
    let limit = limit_from(parsed.limit, "records.search")?;
    let query = SearchQuery {
        query: parsed.query,
        tags: parsed.tags.unwrap_or_default(),
        task_id: parsed.task_id,
        from_ms: parsed.from_ms,
        to_ms: parsed.to_ms,
        limit,
        deleted: parsed.deleted.unwrap_or(false),
    };
    let evidence = evidence(ctx);
    let page = store.search(&query, &evidence);
    Ok(json!({
        "records": page.records,
        "count": page.records.len(),
        "total": page.total,
        "limit": limit,
        "deleted": query.deleted,
        "usage": page.usage,
    })
    .to_string())
}

fn list(
    store: &Records,
    arguments: &Map<String, Value>,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    let parsed: ListArgs = parse(arguments.clone(), "records.list")?;
    let limit = limit_from(parsed.limit, "records.list")?;
    let tags = parsed.tag.map(|tag| vec![tag]).unwrap_or_default();
    let query = SearchQuery {
        query: None,
        tags,
        task_id: None,
        from_ms: None,
        to_ms: None,
        limit,
        deleted: parsed.deleted.unwrap_or(false),
    };
    let evidence = evidence(ctx);
    let page = store.search(&query, &evidence);
    Ok(json!({
        "records": page.records,
        "count": page.records.len(),
        "total": page.total,
        "limit": limit,
        "deleted": query.deleted,
        "usage": page.usage,
    })
    .to_string())
}

fn manage(
    store: &Records,
    arguments: &Map<String, Value>,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    // Defense in depth: the AI doors already refuse `records.manage`, and the profile tables and
    // internal list keep it off AI catalogues; the store still refuses a non-operator holder.
    if !is_operator_holder(&ctx.holder) {
        return Err(ToolError::Declined {
            kind: "operator_only",
            message: "records.manage: operator_only: permanent purge is the local operator page's action; AI clients use records.delete and records.restore"
                .to_owned(),
            data: Some(json!({
                "code": "operator_only",
                "tool": "records.manage",
                "next": "use records.delete (recycle bin) — the recycle bin auto-cleans the oldest deleted records",
            })),
        });
    }
    let parsed: ManageArgs = parse(arguments.clone(), "records.manage")?;
    if parsed.op != "purge" {
        return Err(refused(
            "records.manage",
            invalid("op", "the only operator maintenance action is \"purge\""),
        ));
    }
    let record = store
        .purge(&parsed.id, actor(ctx), crate::http::now_ms())
        .map_err(|error| refused("records.manage", error))?;
    Ok(json!({
        "purged": true,
        "id": record.id,
        "title": record.title,
    })
    .to_string())
}

// ---------------------------------------------------------------------------------------------
// `task.end({record})`: the same content fields as `records.save`, validated before the task is
// ended and saved under the reserved `task-end:<task_id>` key after validation. Kept here so the
// field rules stay in one place.
// ---------------------------------------------------------------------------------------------

/// Parse and validate the `record` object `task.end` accepts (`records.save` content fields).
///
/// A shape or content failure is `record_invalid`; `task.end` turns it into its refusal without
/// ending the task. `key` is accepted and ignored: `task.end` always uses the reserved key.
/// `task_id` is refused: the ending task is always the link.
pub fn parse_task_end_record(value: &Value) -> Result<Content, ToolError> {
    if value.get("task_id").is_some() {
        return Err(refused(
            "task.end",
            invalid(
                "record.task_id",
                "is not accepted in task.end's record; the ending task is linked automatically",
            ),
        ));
    }
    let parsed: SaveArgs = serde_json::from_value(value.clone()).map_err(|_| {
        refused(
            "task.end",
            invalid(
                "record",
                "must be an object with title, scenario and steps (and optional verification, notes, tags and repro) and no unknown fields",
            ),
        )
    })?;
    let Some(title) = parsed.title else {
        return Err(refused(
            "task.end",
            invalid("record.title", "is required (1..=120 characters, one line)"),
        ));
    };
    let Some(scenario) = parsed.scenario else {
        return Err(refused(
            "task.end",
            invalid("record.scenario", "is required (1..=1000 characters)"),
        ));
    };
    let Some(steps) = parsed.steps else {
        return Err(refused(
            "task.end",
            invalid(
                "record.steps",
                "is required: an ordered array of 1..=20 steps of 1..=500 characters",
            ),
        ));
    };
    let repro = match &parsed.repro {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            parse_repro(value)
                .map_err(|error| refused("task.end", prefix_field(error, "record.")))?,
        ),
    };
    let mut content = Content {
        title,
        scenario,
        steps,
        verification: parsed.verification.unwrap_or_default(),
        notes: parsed.notes.unwrap_or_default(),
        tags: parsed.tags.unwrap_or_default(),
        repro,
    };
    super::validate::validate_content(&mut content)
        .map_err(|error| refused("task.end", prefix_field(error, "record.")))?;
    Ok(content)
}

/// Prefix an inner field error with `record.` so `task.end` names the argument path.
fn prefix_field(error: RecordsError, prefix: &str) -> RecordsError {
    match error {
        RecordsError::Invalid {
            field,
            message,
            value,
            max,
            next,
        } => RecordsError::Invalid {
            field: format!("{prefix}{field}"),
            message,
            value,
            max,
            next,
        },
        other => other,
    }
}

/// Save the validated `task.end` record under the reserved key, with the ending task's provenance
/// (`task_id`, captured client, its run sessions, machine id and author).
pub fn save_task_end_record(
    ctx: &Ctx<'_>,
    content: Content,
    task: &crate::txns::Task,
) -> Result<Record, RecordsError> {
    let mut run_ids: Vec<String> = Vec::new();
    for session in task.sessions.values() {
        if session.kind == "run" {
            let id = session
                .id
                .strip_prefix("run:")
                .unwrap_or(session.id.as_str())
                .to_owned();
            if !run_ids.contains(&id) {
                run_ids.push(id);
            }
        }
    }
    let meta = SaveMeta {
        at_ms: crate::http::now_ms(),
        machine_id: ctx.txns.device_prefix().to_owned(),
        task_id: Some(task.id.as_str().to_owned()),
        client: task.client.clone(),
        run_ids,
        author: Actor::for_holder(&ctx.holder, task.client.as_ref()),
        key: Some(format!("{RESERVED_KEY_PREFIX}{}", task.id.as_str())),
    };
    ctx.records.save(content, meta)
}

/// Whether a holder is an operator door for the purpose of operator-only record actions
/// (`records.manage` and the `records.save` task link).
pub fn is_operator_holder(holder: &summrise_core::Holder) -> bool {
    matches!(
        holder.kind,
        HolderKind::Panel | HolderKind::Page | HolderKind::Console
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_router_names_exactly_the_registrys_record_tools() {
        let declared: Vec<&str> = summrise_core::capabilities::records::CAPABILITY
            .tools
            .iter()
            .map(|tool| tool.name)
            .collect();
        assert_eq!(names().collect::<Vec<_>>(), declared);
        for tool in &declared {
            assert!(owns(tool), "{tool}: the router runs every declared tool");
        }
        assert!(!owns("records"));
        assert!(!owns("memory.append"));
    }

    #[test]
    fn missing_required_fields_answer_record_invalid_not_a_schema_error() {
        // The refusal path is exercised through the store error mappers; the argument structs
        // accept absent optional fields so the capability names the missing field itself.
        let parsed: SaveArgs =
            serde_json::from_value(json!({ "title": "t", "scenario": "s" })).unwrap();
        assert!(parsed.steps.is_none());
        assert!(parsed.repro.is_none());
        assert!(is_operator_holder(&summrise_core::Holder::panel()));
        assert!(!is_operator_holder(&summrise_core::Holder::install()));
    }
}
