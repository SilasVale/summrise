//! The authority half of the finalize validators: the four authority SHAs,
//! the message they sign, the trusted-pin precheck and the full authority
//! validation. Extracted verbatim from `finalize_validate.rs` as a split
//! cut; the parent module header keeps the pack/deviation register and
//! re-exports the moved public names so the module path is unchanged.

use serde_json::Value;

use super::config::{asset_map, asset_maps_equal};
use super::py_value::{
    get, null_value, py_eq, py_or3, py_str, py_truthy, require_key, require_object,
};
use super::{fullmatch_hex, need, refusal, FinalizeValidateError};

/// The four authority SHAs (`authority_shas` return shape). Missing values
/// are JSON `null`, mirroring Python `None` from `.get`.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthorityShas {
    pub main: Value,
    pub tag: Value,
    pub source: Value,
    pub draft_target: Value,
}

impl AuthorityShas {
    pub fn null() -> Self {
        Self {
            main: Value::Null,
            tag: Value::Null,
            source: Value::Null,
            draft_target: Value::Null,
        }
    }

    pub fn values(&self) -> [&Value; 4] {
        [&self.main, &self.tag, &self.source, &self.draft_target]
    }
}

/// `c.get(key, '')` fed to `re.fullmatch`: a missing key yields `''`, a
/// present non-string is a `TypeError` in Python -> generic.

/// `authority_shas(c, snapshot)`: live snapshot wins over the nested
/// `authority` object, which wins over top-level keys; source is always
/// `c.source_sha`. Python `or` fallthrough (empty string falls back) is
/// reproduced via [`py_or3`].
pub fn authority_shas(
    config: &Value,
    snapshot: Option<&Value>,
) -> Result<AuthorityShas, FinalizeValidateError> {
    require_object(config)?;
    if let Some(snap) = snapshot {
        require_object(snap)?;
    }
    let authority_map = match get(config, "authority") {
        Some(Value::Object(map)) => Some(map),
        _ => None,
    };
    let auth_get = |key: &str| authority_map.and_then(|map| map.get(key));
    let live = |row_key: &str, field: &str| -> Result<Option<Value>, FinalizeValidateError> {
        let Some(snap) = snapshot else {
            return Ok(None);
        };
        match get(snap, row_key) {
            None => Ok(None),
            Some(value) if !py_truthy(value) => Ok(None),
            Some(Value::Object(map)) => Ok(map.get(field).cloned()),
            Some(_) => Err(FinalizeValidateError::Generic),
        }
    };
    let live_main = live("main", "sha")?;
    let live_tag = live("tag", "sha")?;
    let live_target = live("release", "target_commitish")?;
    Ok(AuthorityShas {
        main: py_or3(
            live_main.as_ref(),
            auth_get("main_sha"),
            get(config, "main_sha"),
        ),
        tag: py_or3(
            live_tag.as_ref(),
            auth_get("tag_sha"),
            get(config, "tag_sha"),
        ),
        source: get(config, "source_sha")
            .cloned()
            .unwrap_or_else(null_value),
        draft_target: py_or3(
            live_target.as_ref(),
            auth_get("draft_target_commitish"),
            get(config, "draft_target_commitish"),
        ),
    })
}

pub fn authority_message(shas: &AuthorityShas, reason: &str) -> String {
    format!(
        "{reason}: main={} tag={} source={} draft_target={}",
        py_str(&shas.main),
        py_str(&shas.tag),
        py_str(&shas.source),
        py_str(&shas.draft_target)
    )
}

/// `precheck_authority(c, snapshot)`. Returns `None` for the Python early
/// return (no snapshot and nothing configured).
pub fn precheck_authority(
    config: &Value,
    snapshot: Option<&Value>,
) -> Result<Option<AuthorityShas>, FinalizeValidateError> {
    require_object(config)?;
    let authority_is_dict = matches!(get(config, "authority"), Some(Value::Object(_)));
    let any_configured = ["main_sha", "tag_sha", "draft_target_commitish", "authority"]
        .iter()
        .any(|key| get(config, key).is_some());
    let configured = authority_is_dict || any_configured;
    if snapshot.is_none() && !configured {
        return Ok(None);
    }
    let shas = authority_shas(config, snapshot)?;
    if snapshot.is_none() {
        for (key, value) in [
            ("main", &shas.main),
            ("tag", &shas.tag),
            ("draft_target", &shas.draft_target),
        ] {
            let text = if py_truthy(value) {
                py_str(value)
            } else {
                String::new()
            };
            need(fullmatch_hex(&text, 40), format!("authority tuple {key}"))?;
        }
    }
    if shas.values().iter().any(|value| !py_truthy(value)) {
        return Err(refusal(format!(
            "{}; refusing before any asset download",
            authority_message(&shas, "stale authority tuple: main/tag/source SHA differs")
        )));
    }
    // `len(set(values))` in Python raises TypeError on unhashable values.
    if shas
        .values()
        .iter()
        .any(|value| matches!(value, Value::Array(_) | Value::Object(_)))
    {
        return Err(FinalizeValidateError::Generic);
    }
    let mut distinct: Vec<&Value> = Vec::new();
    for value in shas.values() {
        if !distinct.iter().any(|seen| py_eq(seen, value)) {
            distinct.push(value);
        }
    }
    if distinct.len() != 1 {
        return Err(refusal(format!(
            "{}; refusing before any asset download",
            authority_message(&shas, "stale authority tuple: main/tag/source SHA differs")
        )));
    }
    Ok(Some(shas))
}

/// `validate_authority(c, s, draft)`. The Python loop tuple is built up
/// front, so `ci_run_id`/`installer_run_id`/`tag` are fetched before any
/// row check; `source_sha` is fetched lazily per comparison (short-circuit
/// `and`), exactly as in the source expression.
pub fn validate_authority(
    config: &Value,
    snapshot: &Value,
    draft: bool,
) -> Result<AuthorityShas, FinalizeValidateError> {
    require_object(config)?;
    require_object(snapshot)?;
    let shas = authority_shas(config, Some(snapshot))?;
    need(
        py_eq(&shas.main, &shas.tag)
            && py_eq(&shas.main, &shas.source)
            && py_eq(&shas.main, &shas.draft_target),
        authority_message(&shas, "main/tag/source SHA differs"),
    )?;
    let ci_ident = require_key(config, "ci_run_id")?.clone();
    let installer_ident = require_key(config, "installer_run_id")?.clone();
    let tag_value = require_key(config, "tag")?.clone();
    let rows: [(&str, Value, Value, &str, &[&str]); 2] = [
        (
            "ci",
            ci_ident,
            Value::from("main"),
            ".github/workflows/ci.yml",
            &["push"],
        ),
        (
            "installer",
            installer_ident,
            tag_value,
            ".github/workflows/installer.yml",
            &["push", "workflow_dispatch"],
        ),
    ];
    for (label, ident, branch, path, events) in rows {
        let row = require_key(snapshot, label)?;
        require_object(row)?;
        let mut ok = py_eq(get(row, "id").unwrap_or(&Value::Null), &ident);
        if ok {
            let source = require_key(config, "source_sha")?;
            ok = py_eq(get(row, "head_sha").unwrap_or(&Value::Null), source);
        }
        if ok {
            ok = py_eq(get(row, "head_branch").unwrap_or(&Value::Null), &branch);
        }
        if ok {
            ok = py_eq(get(row, "path").unwrap_or(&Value::Null), &Value::from(path));
        }
        if ok {
            let event = get(row, "event").unwrap_or(&Value::Null);
            ok = events
                .iter()
                .any(|candidate| py_eq(event, &Value::from(*candidate)));
        }
        if ok {
            ok = py_eq(
                get(row, "status").unwrap_or(&Value::Null),
                &Value::from("completed"),
            );
        }
        if ok {
            ok = py_eq(
                get(row, "conclusion").unwrap_or(&Value::Null),
                &Value::from("success"),
            );
        }
        need(ok, format!("{label} authority differs"))?;
    }
    let release = require_key(snapshot, "release")?;
    require_object(release)?;
    let null = Value::Null;
    let mut ok = {
        let release_id = require_key(config, "release_id")?;
        py_eq(get(release, "id").unwrap_or(&null), release_id)
    };
    if ok {
        let tag = require_key(config, "tag")?;
        ok = py_eq(get(release, "tag_name").unwrap_or(&null), tag);
    }
    if ok {
        let source = require_key(config, "source_sha")?;
        ok = py_eq(get(release, "target_commitish").unwrap_or(&null), source);
    }
    if ok {
        ok = matches!(get(release, "draft"), Some(Value::Bool(flag)) if *flag == draft);
    }
    need(ok, "release identity/state differs")?;
    let release_assets = asset_map(get(release, "assets"))?;
    let expected_assets = asset_map(Some(require_key(config, "expected_assets")?))?;
    need(
        asset_maps_equal(&release_assets, &expected_assets),
        "release asset identity changed",
    )?;
    if !draft {
        let channel = require_key(config, "channel")?;
        let want_prerelease = py_eq(channel, &Value::from("canary"));
        let ok = matches!(get(release, "prerelease"), Some(Value::Bool(flag)) if *flag == want_prerelease);
        need(ok, "published channel state differs")?;
    }
    Ok(shas)
}
