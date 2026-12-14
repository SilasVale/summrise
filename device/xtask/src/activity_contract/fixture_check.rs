//! Manifest validation and fixture cross-checks: the manifest's shape
//! and disk-set rules, fixture pointer resolution and fixed times, the
//! projection and adapter expectations, and the per-fixture
//! schema/cross-check driver. Extracted verbatim from
//! `activity_contract.rs` as the fourth split cut (after `pattern`,
//! `source_guard` and `schema_check`); the parent header keeps the
//! deviation register.
//!
//! `check_fixtures` is the only entry the parent run calls; the items the
//! parent's test module pins are exposed to it. The generic JS-semantics
//! helpers and the shared tables stay in the parent and are imported here;
//! `validate_schema` comes from the sibling `schema_check`.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

use super::js_value::{
    array_items, as_integer_i128, deep_equal, field, is_js_integer, is_object, js_interp,
    js_strict_eq, js_truthy, present, property_path, NULL_VALUE,
};
use super::schema_check::validate_schema;
use super::tool_verb::TOOL_VERBS;
use super::{fail, parse_json, read_lossy, GROUPS, STATUSES};

fn assert_only_keys(
    value: &Value,
    allowed: &std::collections::HashSet<String>,
    path: &str,
) -> Result<(), String> {
    if let Value::Object(map) = value {
        for key in map.keys() {
            if !allowed.contains(key) {
                return Err(fail(
                    &property_path(path, key),
                    "unexpected fixture property",
                ));
            }
        }
    }
    Ok(())
}

fn key_set(keys: &[&str]) -> std::collections::HashSet<String> {
    keys.iter().map(|key| (*key).to_string()).collect()
}

fn require_keys(value: &Value, keys: &[&str], path: &str) -> Result<(), String> {
    for key in keys {
        if present(value, key).is_none() {
            return Err(fail(
                &property_path(path, key),
                "required fixture section is missing",
            ));
        }
    }
    Ok(())
}

// ─── manifest validation ────────────────────────────────────────────────────

pub(super) fn manifest_name_form(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => js_interp(other),
    }
}

fn posix_basename(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rsplit_once('/') {
        Some((_, base)) => base.to_string(),
        None => trimmed.to_string(),
    }
}

pub(super) fn validate_manifest(manifest: &Value, disk_files: &[String]) -> Result<(), String> {
    let version_ok = is_object(manifest)
        && as_integer_i128(field(manifest, "schema_version")).is_some_and(|v| v == 1)
        && field(manifest, "schema_version").is_number();
    if !version_ok {
        return Err(fail("manifest.schema_version", "expected schema version 1"));
    }
    let fixtures_value = field(manifest, "fixtures");
    if !matches!(fixtures_value, Value::Array(_)) {
        return Err(fail("manifest.fixtures", "expected an array"));
    }
    let entries = array_items(fixtures_value);
    let names: Vec<String> = entries
        .iter()
        .map(|entry| manifest_name_form(field(entry, "file")))
        .collect();
    let unique: std::collections::HashSet<&String> = names.iter().collect();
    if unique.len() != names.len() {
        return Err(fail("manifest.fixtures", "duplicate fixture file entry"));
    }
    let mut sorted_names = names.clone();
    sorted_names.sort();
    if names != sorted_names {
        return Err(fail("manifest.fixtures", "entries must be sorted by file"));
    }
    let mut sorted_disk = disk_files.to_vec();
    sorted_disk.sort();
    if sorted_names != sorted_disk {
        return Err(fail(
            "manifest.fixtures",
            &format!(
                "fixture list does not exactly match disk files (manifest: {}; disk: {})",
                names.join(", "),
                sorted_disk.join(", ")
            ),
        ));
    }

    let common_keys = key_set(&[
        "file",
        "kind",
        "profile",
        "schema",
        "input",
        "expected",
        "time_labels",
        "query",
    ]);
    for (index, entry) in entries.iter().enumerate() {
        let path = format!("manifest.fixtures[{index}]");
        if !is_object(entry) {
            return Err(fail(&path, "entry must be an object"));
        }
        assert_only_keys(entry, &common_keys, &path)?;
        for key in [
            "file",
            "kind",
            "profile",
            "schema",
            "input",
            "expected",
            "time_labels",
        ] {
            if !field(entry, key).is_string() {
                return Err(fail(&format!("{path}.{key}"), "expected a string"));
            }
        }
        let file = field(entry, "file").as_str().unwrap_or("");
        if posix_basename(file) != file || !file.ends_with(".json") || file == "manifest.json" {
            return Err(fail(
                &format!("{path}.file"),
                "expected a fixture JSON basename",
            ));
        }
        if field(entry, "time_labels").as_str() != Some("/time_labels") {
            return Err(fail(
                &format!("{path}.time_labels"),
                "expected /time_labels",
            ));
        }
        let kind = field(entry, "kind").as_str().unwrap_or("");
        let profile = field(entry, "profile").as_str().unwrap_or("");
        let schema = field(entry, "schema").as_str().unwrap_or("");
        let input = field(entry, "input").as_str().unwrap_or("");
        let expected = field(entry, "expected").as_str().unwrap_or("");
        if kind == "projection" {
            if profile != "workspace" || schema != "workspace.schema.json" {
                return Err(fail(
                    &path,
                    "projection fixture must use the workspace profile/schema",
                ));
            }
            let query = field(entry, "query").as_str().unwrap_or("");
            if input != "/facts" || query != "/query" || expected != "/expected" {
                return Err(fail(
                    &path,
                    "projection fixture pointers do not match the contract",
                ));
            }
        } else if kind == "adapter" {
            if profile == "workspace" {
                if schema != "workspace.schema.json"
                    || input != "/canonical"
                    || expected != "/expected_workspace"
                {
                    return Err(fail(
                        &path,
                        "workspace adapter fixture pointers do not match the contract",
                    ));
                }
            } else if profile == "activity" {
                if schema != "activity.schema.json"
                    || input != "/canonical"
                    || expected != "/expected_activity"
                {
                    return Err(fail(
                        &path,
                        "activity adapter fixture pointers do not match the contract",
                    ));
                }
            } else {
                return Err(fail(
                    &format!("{path}.profile"),
                    "adapter profile must be workspace or activity",
                ));
            }
            if present(entry, "query").is_some() {
                return Err(fail(
                    &format!("{path}.query"),
                    "adapter fixtures do not have a query",
                ));
            }
        } else {
            return Err(fail(
                &format!("{path}.kind"),
                "fixture kind must be projection or adapter",
            ));
        }
    }
    Ok(())
}

fn resolve_fixture_pointer(fixture: &Value, pointer: &str, label: &str) -> Result<Value, String> {
    if !pointer.starts_with('/') {
        return Err(fail(label, "expected an absolute fixture pointer"));
    }
    let mut current: Value = fixture.clone();
    for raw_part in pointer[1..].split('/') {
        let part = raw_part.replace("~1", "/").replace("~0", "~");
        let next = match &current {
            Value::Object(map) => map.get(&part).cloned(),
            Value::Array(items) => {
                if part == "length" {
                    Some(Value::from(items.len()))
                } else if let Ok(index) = part.parse::<usize>() {
                    items.get(index).cloned()
                } else {
                    None
                }
            }
            _ => None,
        };
        match next {
            Some(value) => current = value,
            None => {
                return Err(fail(
                    label,
                    &format!("fixture pointer '{pointer}' does not resolve"),
                ));
            }
        }
    }
    Ok(current)
}

fn fixed_time(fixture: &Value, at_ms: &Value, path: &str) -> Result<Value, String> {
    let labels = field(fixture, "time_labels");
    let key = js_interp(at_ms);
    let holder = present(labels, &key);
    if !is_object(labels) || holder.is_none() {
        return Err(fail(
            &property_path(path, "time_labels"),
            &format!("missing fixed time label for {}", js_interp(at_ms)),
        ));
    }
    Ok(field(holder.unwrap_or(&NULL_VALUE), "time").clone())
}

fn check_workspace_event_identity(
    event: &Value,
    source_boot: &str,
    path: &str,
) -> Result<(), String> {
    let event_boot = field(event, "source_boot");
    let boot_ok = event_boot
        .as_str()
        .is_some_and(|s| !s.is_empty() && s == source_boot);
    if !boot_ok {
        return Err(fail(
            &property_path(path, "source_boot"),
            "event source_boot must be non-empty and match the fixture",
        ));
    }
    let id_value = field(event, "id");
    if !is_js_integer(id_value) || as_integer_i128(id_value).is_none_or(|v| v < 0) {
        return Err(fail(
            &property_path(path, "id"),
            "device event id must be a non-negative integer",
        ));
    }
    let expected_key = format!(
        "{}:{}",
        event_boot.as_str().unwrap_or(""),
        js_interp(id_value)
    );
    if !js_strict_eq(field(event, "key"), &Value::String(expected_key.clone())) {
        return Err(fail(
            &property_path(path, "key"),
            &format!("expected '{expected_key}'"),
        ));
    }
    Ok(())
}

fn count_field(counts: &Value, key: &str) -> i128 {
    as_integer_i128(field(counts, key)).unwrap_or(0)
}

pub(super) fn check_projection(fixture: &Value, source_boot: &str) -> Result<(), String> {
    assert_only_keys(
        fixture,
        &key_set(&[
            "schema_version",
            "profile",
            "source_boot",
            "facts",
            "query",
            "time_labels",
            "expected",
        ]),
        "$",
    )?;
    let facts = field(fixture, "facts");
    let query = field(fixture, "query");
    let expected = field(fixture, "expected");

    if !js_strict_eq(
        field(facts, "source_boot"),
        &Value::String(source_boot.to_string()),
    ) {
        return Err(fail(
            "$.facts.source_boot",
            "facts source_boot must match the fixture",
        ));
    }
    let expected_version = field(expected, "schema_version");
    if !(expected_version.is_number() && as_integer_i128(expected_version).is_some_and(|v| v == 1))
    {
        return Err(fail(
            "$.expected.schema_version",
            "expected schema version 1",
        ));
    }
    let audit_is_null = matches!(field(facts, "audit"), Value::Null);
    if !js_strict_eq(
        field(expected, "audit_unreadable"),
        &Value::Bool(audit_is_null),
    ) {
        return Err(fail(
            "$.expected.audit_unreadable",
            "must agree with facts.audit",
        ));
    }
    let events = array_items(field(expected, "events"));
    let counts = field(expected, "counts");
    if audit_is_null {
        if !events.is_empty() {
            return Err(fail(
                "$.expected.events",
                "unreadable audit must produce no events",
            ));
        }
        if count_field(counts, "calls") != 0
            || count_field(counts, "failures") != 0
            || count_field(counts, "refusals") != 0
        {
            return Err(fail(
                "$.expected.counts",
                "unreadable audit must have zero calls, failures, and refusals",
            ));
        }
    }
    let limit_value = field(query, "limit");
    let limit = as_integer_i128(limit_value);
    if !is_js_integer(limit_value) || limit.is_none_or(|v| !(0..=50).contains(&v)) {
        return Err(fail("$.query.limit", "limit must be between 0 and 50"));
    }
    let limit = limit.unwrap_or(0);
    if (events.len() as i128) > limit {
        return Err(fail(
            "$.expected.events",
            &format!(
                "returned events exceed query limit {}",
                js_interp(limit_value)
            ),
        ));
    }
    let requested = field(query, "requested_session").clone();
    let sessions = array_items(field(expected, "sessions"));
    if js_truthy(field(expected, "missing_session")) {
        let requested_present = !matches!(requested, Value::Null)
            && sessions
                .iter()
                .any(|session| js_strict_eq(field(session, "id"), &requested));
        if requested_present {
            return Err(fail(
                "$.expected.sessions",
                "missing Session must be absent from the Session list",
            ));
        }
        if count_field(counts, "calls") != 0
            || count_field(counts, "failures") != 0
            || count_field(counts, "refusals") != 0
        {
            return Err(fail(
                "$.expected.counts",
                "missing Session must have zero calls, failures, and refusals",
            ));
        }
    }

    let mut seen_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (index, event) in events.iter().enumerate() {
        let path = format!("$.expected.events[{index}]");
        check_workspace_event_identity(event, source_boot, &path)?;
        let key = manifest_name_form(field(event, "key"));
        if seen_keys.contains(&key) {
            return Err(fail(
                &property_path(&path, "key"),
                &format!("duplicate event key '{}'", js_interp(field(event, "key"))),
            ));
        }
        seen_keys.insert(key);
        let group = field(event, "group");
        if !group.as_str().is_some_and(|g| GROUPS.contains(&g)) {
            return Err(fail(
                &property_path(&path, "group"),
                "unknown resource group",
            ));
        }
        let status = field(event, "status");
        if !status.as_str().is_some_and(|s| STATUSES.contains(&s)) {
            return Err(fail(&property_path(&path, "status"), "unknown call status"));
        }
        let wanted_time = fixed_time(fixture, field(event, "at_ms"), &path)?;
        if !js_strict_eq(field(event, "time"), &wanted_time) {
            return Err(fail(
                &property_path(&path, "time"),
                "does not match its fixed time label",
            ));
        }
    }

    let calls = count_field(counts, "calls");
    let failures = count_field(counts, "failures");
    let refusals = count_field(counts, "refusals");
    // JS comparisons against a non-numeric count are all false; the
    // shipped schemas pin counts to unsigned integers before this runs,
    // so treating an unreadable count as 0 is unreachable in the CLI.
    let count_is_numeric = |key: &str| field(counts, key).is_number();
    if count_is_numeric("calls") && calls < events.len() as i128 {
        return Err(fail(
            "$.expected.counts.calls",
            "cannot be less than returned events",
        ));
    }
    if count_is_numeric("failures") && failures > calls {
        return Err(fail(
            "$.expected.counts.failures",
            "failures cannot exceed calls",
        ));
    }
    if count_is_numeric("refusals") && refusals > calls {
        return Err(fail(
            "$.expected.counts.refusals",
            "refusals cannot exceed calls",
        ));
    }
    let returned_failures = events
        .iter()
        .filter(|event| field(event, "status").as_str() == Some("failed"))
        .count() as i128;
    let returned_refusals = events
        .iter()
        .filter(|event| field(event, "status").as_str() == Some("refused"))
        .count() as i128;
    if count_is_numeric("failures") && failures < returned_failures {
        return Err(fail(
            "$.expected.counts.failures",
            "must include every returned failed event",
        ));
    }
    if count_is_numeric("refusals") && refusals < returned_refusals {
        return Err(fail(
            "$.expected.counts.refusals",
            "must include every returned refused event",
        ));
    }
    if count_is_numeric("failures")
        && count_is_numeric("refusals")
        && count_is_numeric("calls")
        && failures + refusals > calls
    {
        return Err(fail(
            "$.expected.counts",
            "failures plus refusals cannot exceed calls",
        ));
    }

    let truncated = js_truthy(field(expected, "truncated"));
    let audit_truncated = js_truthy(field(facts, "audit_truncated"));
    if !truncated && count_is_numeric("calls") && calls > events.len() as i128 {
        return Err(fail(
            "$.expected.truncated",
            "whole-window calls exceed the returned page, so output must be truncated",
        ));
    }
    if audit_truncated && !truncated {
        return Err(fail(
            "$.expected.truncated",
            "an audit cut must mark output truncated",
        ));
    }
    if truncated
        && !audit_truncated
        && (audit_is_null || events.len() as i128 != limit || calls <= events.len() as i128)
    {
        return Err(fail(
            "$.expected.truncated",
            "without an audit cut, truncation must agree with a capped result",
        ));
    }

    let selected = field(expected, "selected_session").clone();
    if requested.as_str() == Some("machine") {
        if !matches!(selected, Value::Null)
            || !js_truthy(field(expected, "machine_work"))
            || js_truthy(field(expected, "missing_session"))
        {
            return Err(fail(
                "$.expected",
                "Machine selection invariants do not match the query",
            ));
        }
    } else if !matches!(requested, Value::Null) {
        if js_truthy(field(expected, "machine_work")) {
            return Err(fail(
                "$.expected.machine_work",
                "an explicit Session selection cannot be Machine work",
            ));
        }
        if js_truthy(field(expected, "missing_session")) {
            if !matches!(selected, Value::Null) || !events.is_empty() {
                return Err(fail(
                    "$.expected",
                    "a missing Session must select nothing and return no events",
                ));
            }
        } else if !js_strict_eq(&selected, &requested) {
            return Err(fail(
                "$.expected.selected_session",
                "selection must equal the requested Session",
            ));
        }
    } else if js_truthy(field(expected, "missing_session"))
        || !js_strict_eq(
            field(expected, "machine_work"),
            &Value::Bool(matches!(selected, Value::Null)),
        )
    {
        return Err(fail(
            "$.expected",
            "automatic selection has inconsistent Machine/missing-Session flags",
        ));
    }
    for (index, event) in events.iter().enumerate() {
        let path = format!("$.expected.events[{index}]");
        if js_truthy(field(expected, "machine_work"))
            && !matches!(field(event, "session"), Value::Null)
        {
            return Err(fail(
                &property_path(&path, "session"),
                "Machine work must not claim a Session",
            ));
        }
        if !matches!(selected, Value::Null) && !js_strict_eq(field(event, "session"), &selected) {
            return Err(fail(
                &property_path(&path, "session"),
                "event Session must match the selection",
            ));
        }
    }
    if !matches!(selected, Value::Null)
        && !sessions
            .iter()
            .any(|session| js_strict_eq(field(session, "id"), &selected))
    {
        return Err(fail(
            "$.expected.selected_session",
            "selected Session is absent from the Session list",
        ));
    }
    let mut session_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    for session in sessions.iter() {
        if !session_ids.insert(manifest_name_form(field(session, "id"))) {
            return Err(fail("$.expected.sessions", "duplicate Session id"));
        }
    }
    Ok(())
}

fn object_from_pairs(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = serde_json::Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}

fn cloned_field(value: &Value, key: &str) -> Value {
    present(value, key).cloned().unwrap_or(Value::Null)
}

fn nullish_field(value: &Value, key: &str) -> Value {
    match present(value, key) {
        None | Some(Value::Null) => Value::String(String::new()),
        Some(other) => other.clone(),
    }
}

pub(super) fn workspace_adapter_output(record: &Value, time: &Value) -> Value {
    let event = field(record, "event");
    object_from_pairs(vec![
        ("id", cloned_field(event, "call_id")),
        ("at_ms", cloned_field(event, "at_ms")),
        ("time", time.clone()),
        ("tool", cloned_field(event, "tool")),
        ("group", cloned_field(event, "group")),
        ("summary", cloned_field(event, "summary")),
        ("status", cloned_field(event, "status")),
        ("session", cloned_field(event, "session")),
        ("txn", cloned_field(event, "txn")),
        ("args", cloned_field(record, "args")),
        ("outcome", cloned_field(record, "outcome")),
        ("source_boot", cloned_field(event, "source_boot")),
        ("key", cloned_field(event, "key")),
    ])
}

pub(super) fn activity_adapter_output(record: &Value, time: &Value) -> Value {
    let event = field(record, "event");
    let running = matches!(present(event, "end_seq"), Some(Value::Null))
        && matches!(present(event, "ended_at_ms"), Some(Value::Null));
    let status = if running {
        "running"
    } else if field(event, "status").as_str() == Some("ok") {
        "ok"
    } else {
        "failed"
    };
    let tool = field(event, "tool").as_str().unwrap_or("");
    let args = field(record, "args").as_str().unwrap_or("");
    let session = if tool.starts_with("terminal.") && args.starts_with("session=") {
        args["session=".len()..].to_string()
    } else {
        String::new()
    };
    let verb = TOOL_VERBS
        .iter()
        .find(|(name, _)| *name == tool)
        .map(|(_, verb)| *verb)
        .unwrap_or("");
    let group = if field(event, "group").as_str() == Some("browser") {
        Value::String("other".to_string())
    } else {
        cloned_field(event, "group")
    };
    object_from_pairs(vec![
        ("id", cloned_field(event, "call_id")),
        ("seq", cloned_field(event, "source_seq")),
        ("end_seq", cloned_field(event, "end_seq")),
        ("at_ms", cloned_field(event, "at_ms")),
        ("time", time.clone()),
        ("started", cloned_field(record, "started")),
        ("duration_ms", cloned_field(record, "duration_ms")),
        ("running", Value::Bool(running)),
        ("tool", cloned_field(event, "tool")),
        ("verb", Value::String(verb.to_string())),
        ("group", group),
        ("decision", nullish_field(record, "decision")),
        ("status", Value::String(status.to_string())),
        ("failed", Value::Bool(status == "failed")),
        ("caller", nullish_field(record, "transport")),
        ("args", cloned_field(record, "args")),
        ("outcome", cloned_field(record, "outcome")),
        ("error", nullish_field(record, "error_kind")),
        ("run_id", nullish_field(record, "run_id")),
        ("session", Value::String(session)),
        ("turn", Value::Bool(false)),
        ("turn_label", Value::String(String::new())),
    ])
}

fn check_adapter(fixture: &Value, entry: &Value, source_boot: &str) -> Result<(), String> {
    let expected_pointer = field(entry, "expected").as_str().unwrap_or("");
    let expected_key: String = expected_pointer.chars().skip(1).collect();
    let mut allowed = key_set(&[
        "schema_version",
        "profile",
        "source_boot",
        "canonical",
        "time_labels",
    ]);
    allowed.insert(expected_key);
    assert_only_keys(fixture, &allowed, "$")?;
    let record = field(fixture, "canonical");
    let event = field(record, "event");
    if field(event, "source_boot").as_str() != Some(source_boot) || source_boot.is_empty() {
        return Err(fail(
            "$.canonical.event.source_boot",
            "must be non-empty and match the fixture",
        ));
    }
    let call_id = field(event, "call_id");
    if !is_js_integer(call_id) || as_integer_i128(call_id).is_none_or(|v| v < 0) {
        return Err(fail(
            "$.canonical.event.call_id",
            "device adapter requires a numeric call id",
        ));
    }
    let expected_key_value = format!("{source_boot}:{}", js_interp(call_id));
    if !js_strict_eq(
        field(event, "key"),
        &Value::String(expected_key_value.clone()),
    ) {
        return Err(fail(
            "$.canonical.event.key",
            &format!("expected '{expected_key_value}'"),
        ));
    }
    let time = fixed_time(fixture, field(event, "at_ms"), "$.canonical.event")?;
    let label = format!("$.{expected_pointer}");
    let actual = resolve_fixture_pointer(fixture, expected_pointer, &label)?;
    let expected_value = if field(entry, "profile").as_str() == Some("workspace") {
        workspace_adapter_output(record, &time)
    } else {
        activity_adapter_output(record, &time)
    };
    if !deep_equal(&actual, &expected_value) {
        return Err(fail(
            &label,
            "adapter output does not match the canonical record and fixed time label",
        ));
    }
    Ok(())
}

pub(super) fn validate_fixture(
    fixture: &Value,
    entry: &Value,
    schemas: &HashMap<String, Value>,
) -> Result<(), String> {
    let file = manifest_name_form(field(entry, "file"));
    let schema_name = field(entry, "schema").as_str().unwrap_or("").to_string();
    let Some(schema) = schemas.get(&schema_name) else {
        return Err(fail(
            &format!("fixture '{file}'"),
            &format!("schema '{schema_name}' was not loaded"),
        ));
    };
    validate_schema(fixture, schema)?;
    let source_boot_value = field(fixture, "source_boot");
    let Some(source_boot) = source_boot_value.as_str() else {
        return Err(fail("$.source_boot", "must be a non-empty string"));
    };
    if source_boot.is_empty() {
        return Err(fail("$.source_boot", "must be a non-empty string"));
    }
    let source_boot_owned = source_boot.to_string();
    match field(entry, "kind").as_str() {
        Some("projection") => {
            require_keys(fixture, &["facts", "query", "expected"], "$")?;
            check_projection(fixture, &source_boot_owned)
        }
        Some("adapter") => {
            let expected_pointer = field(entry, "expected").as_str().unwrap_or("");
            let expected_key: String = expected_pointer.chars().skip(1).collect();
            require_keys(fixture, &["canonical", &expected_key], "$")?;
            check_adapter(fixture, entry, &source_boot_owned)
        }
        _ => Err(fail(
            &format!("fixture '{file}'"),
            "unsupported fixture kind",
        )),
    }
}

pub(super) fn check_fixtures(contract_dir: &Path, rel_prefix: &str) -> Result<usize, String> {
    let fixtures_dir = contract_dir.join("fixtures");
    let manifest_rel = format!("{rel_prefix}/fixtures/manifest.json");
    let manifest_text = read_lossy(&fixtures_dir.join("manifest.json"), &manifest_rel)?;
    let manifest = parse_json(&manifest_text, "manifest.json")?;
    let disk_files: Vec<String> = {
        let read_dir = std::fs::read_dir(&fixtures_dir)
            .map_err(|error| format!("{rel_prefix}/fixtures: {error}"))?;
        let mut names: Vec<String> = Vec::new();
        for entry in read_dir {
            let entry = entry.map_err(|error| format!("{rel_prefix}/fixtures: {error}"))?;
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        names.retain(|name| name.ends_with(".json") && name != "manifest.json");
        names.sort();
        names
    };
    validate_manifest(&manifest, &disk_files)?;

    let mut schemas: HashMap<String, Value> = HashMap::new();
    let mut count = 0usize;
    for entry in array_items(field(&manifest, "fixtures")) {
        let schema_name = field(entry, "schema").as_str().unwrap_or("").to_string();
        if !schemas.contains_key(&schema_name) {
            let schema_rel = format!("{rel_prefix}/{schema_name}");
            let schema_text = read_lossy(&contract_dir.join(&schema_name), &schema_rel)?;
            let schema = parse_json(&schema_text, &schema_name)?;
            schemas.insert(schema_name.clone(), schema);
        }
        let file = manifest_name_form(field(entry, "file"));
        let fixture_rel = format!("{rel_prefix}/fixtures/{file}");
        let fixture_text = read_lossy(&fixtures_dir.join(&file), &fixture_rel)?;
        let fixture = parse_json(&fixture_text, &file)?;
        validate_fixture(&fixture, entry, &schemas)
            .map_err(|message| format!("{file}: {message}"))?;
        count += 1;
    }
    Ok(count)
}
