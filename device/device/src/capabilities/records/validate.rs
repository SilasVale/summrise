//! Content validation for operation records: bounds, one-line rules, tag normalization and the
//! `repro` shape (1..=20 actions, legal `expect` fields, compilable output regexes).
//!
//! Field errors are `record_invalid` with the field name and the measured value/limit; they never
//! echo the content. The store additionally enforces the 16 KiB full-record cap once provenance
//! fields are attached.

use std::collections::HashSet;

use summrise_core::capabilities::records::{
    EXPECT_PATTERN_MAX_CHARS, NOTES_MAX_CHARS, RECORD_MAX_BYTES, REPRO_ACTIONS_MAX,
    SCENARIO_MAX_CHARS, STEPS_MAX, STEP_MAX_CHARS, TAGS_MAX, TAG_MAX_CHARS, TITLE_MAX_CHARS,
    VERIFICATION_MAX_CHARS, WORKSPACE_ROOT_MAX_CHARS,
};

use super::error::RecordsError;
use super::regex_lite::Pattern;
use super::wire::{Content, Repro, ReproAction};

fn invalid(field: impl Into<String>, message: impl Into<String>) -> RecordsError {
    RecordsError::Invalid {
        field: field.into(),
        message: message.into(),
        value: None,
        max: None,
        next: "fix the named field and retry; nothing was written".to_owned(),
    }
}

fn invalid_bound(
    field: impl Into<String>,
    message: impl Into<String>,
    value: u64,
    max: u64,
) -> RecordsError {
    RecordsError::Invalid {
        field: field.into(),
        message: message.into(),
        value: Some(serde_json::json!(value)),
        max: Some(serde_json::json!(max)),
        next: "fix the named field and retry; nothing was written".to_owned(),
    }
}

fn count_chars(text: &str) -> usize {
    text.chars().count()
}

fn reject_line_breaks(field: &str, text: &str) -> Result<(), RecordsError> {
    if text.chars().any(|c| c == '\n' || c == '\r') {
        return Err(invalid(field, "must be a single line (no line breaks)"));
    }
    Ok(())
}

fn reject_controls(field: &str, text: &str) -> Result<(), RecordsError> {
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(invalid(
            field,
            "must not carry control characters other than newlines and tabs",
        ));
    }
    Ok(())
}

/// Normalize whitespace around the short single-line fields and validate every bound. `content`
/// is mutated only by trimming tags and scalar fields to their trimmed value (so what is validated
/// is exactly what is stored). Redaction runs before this, so the stored fields are what is checked.
pub fn validate_content(content: &mut Content) -> Result<(), RecordsError> {
    content.title = content.title.trim().to_owned();
    content.scenario = content.scenario.trim().to_owned();
    content.verification = content.verification.trim().to_owned();
    content.notes = content.notes.trim().to_owned();
    for step in &mut content.steps {
        *step = step.trim().to_owned();
    }

    // Title: 1..=120 characters, one line.
    if content.title.is_empty() {
        return Err(invalid_bound(
            "title",
            "is required and may not be empty",
            0,
            TITLE_MAX_CHARS as u64,
        ));
    }
    reject_line_breaks("title", &content.title)?;
    reject_controls("title", &content.title)?;
    let title_len = count_chars(&content.title);
    if title_len > TITLE_MAX_CHARS {
        return Err(invalid_bound(
            "title",
            "is longer than the title cap",
            title_len as u64,
            TITLE_MAX_CHARS as u64,
        ));
    }

    // Scenario: 1..=1000 characters.
    if content.scenario.is_empty() {
        return Err(invalid_bound(
            "scenario",
            "is required and may not be empty",
            0,
            SCENARIO_MAX_CHARS as u64,
        ));
    }
    reject_controls("scenario", &content.scenario)?;
    let scenario_len = count_chars(&content.scenario);
    if scenario_len > SCENARIO_MAX_CHARS {
        return Err(invalid_bound(
            "scenario",
            "is longer than the scenario cap",
            scenario_len as u64,
            SCENARIO_MAX_CHARS as u64,
        ));
    }

    // Steps: 1..=20 entries, each 1..=500 characters.
    if content.steps.is_empty() {
        return Err(invalid_bound(
            "steps",
            "needs at least one step",
            0,
            STEPS_MAX as u64,
        ));
    }
    if content.steps.len() > STEPS_MAX {
        return Err(invalid_bound(
            "steps",
            "has too many steps",
            content.steps.len() as u64,
            STEPS_MAX as u64,
        ));
    }
    for (index, step) in content.steps.iter().enumerate() {
        if step.is_empty() {
            return Err(invalid_bound(
                format!("steps[{index}]"),
                "a step may not be empty",
                0,
                STEP_MAX_CHARS as u64,
            ));
        }
        reject_controls(&format!("steps[{index}]"), step)?;
        let len = count_chars(step);
        if len > STEP_MAX_CHARS {
            return Err(invalid_bound(
                format!("steps[{index}]"),
                "the step is longer than the step cap",
                len as u64,
                STEP_MAX_CHARS as u64,
            ));
        }
    }

    // Verification: 0..=1000 characters.
    reject_controls("verification", &content.verification)?;
    let verification_len = count_chars(&content.verification);
    if verification_len > VERIFICATION_MAX_CHARS {
        return Err(invalid_bound(
            "verification",
            "is longer than the verification cap",
            verification_len as u64,
            VERIFICATION_MAX_CHARS as u64,
        ));
    }

    // Notes: 0..=1000 characters.
    reject_controls("notes", &content.notes)?;
    let notes_len = count_chars(&content.notes);
    if notes_len > NOTES_MAX_CHARS {
        return Err(invalid_bound(
            "notes",
            "is longer than the notes cap",
            notes_len as u64,
            NOTES_MAX_CHARS as u64,
        ));
    }

    // Tags: 0..=16 entries of 1..=64 characters, single-line, case-insensitively deduplicated.
    if content.tags.len() > TAGS_MAX {
        return Err(invalid_bound(
            "tags",
            "has too many tags",
            content.tags.len() as u64,
            TAGS_MAX as u64,
        ));
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut tags = Vec::with_capacity(content.tags.len());
    for (index, tag) in content.tags.iter().enumerate() {
        let trimmed = tag.trim();
        if trimmed.is_empty() {
            return Err(invalid_bound(
                format!("tags[{index}]"),
                "a tag may not be empty",
                0,
                TAG_MAX_CHARS as u64,
            ));
        }
        reject_line_breaks(&format!("tags[{index}]"), trimmed)?;
        reject_controls(&format!("tags[{index}]"), trimmed)?;
        let len = count_chars(trimmed);
        if len > TAG_MAX_CHARS {
            return Err(invalid_bound(
                format!("tags[{index}]"),
                "the tag is longer than the tag cap",
                len as u64,
                TAG_MAX_CHARS as u64,
            ));
        }
        if seen.insert(trimmed.to_lowercase()) {
            tags.push(trimmed.to_owned());
        }
    }
    content.tags = tags;

    if let Some(repro) = &content.repro {
        validate_repro(repro)?;
    }

    // An early guard on the content half; the exact 16 KiB check covers the full record (with
    // provenance) in the store.
    let content_bytes = serde_json::to_vec(content)
        .map(|bytes| bytes.len())
        .unwrap_or(0);
    if content_bytes > RECORD_MAX_BYTES {
        return Err(invalid_bound(
            "record",
            "the record content is larger than the 16 KiB record cap",
            content_bytes as u64,
            RECORD_MAX_BYTES as u64,
        ));
    }
    Ok(())
}

fn validate_repro(repro: &Repro) -> Result<(), RecordsError> {
    let root = repro.workspace_root.trim().to_owned();
    if root.is_empty() {
        return Err(invalid_bound(
            "repro.workspace_root",
            "is required and may not be empty",
            0,
            WORKSPACE_ROOT_MAX_CHARS as u64,
        ));
    }
    reject_controls("repro.workspace_root", &root)?;
    let len = count_chars(&root);
    if len > WORKSPACE_ROOT_MAX_CHARS {
        return Err(invalid_bound(
            "repro.workspace_root",
            "is longer than the workspace_root cap",
            len as u64,
            WORKSPACE_ROOT_MAX_CHARS as u64,
        ));
    }
    if repro.actions.is_empty() {
        return Err(invalid_bound(
            "repro.actions",
            "needs at least one action",
            0,
            REPRO_ACTIONS_MAX as u64,
        ));
    }
    if repro.actions.len() > REPRO_ACTIONS_MAX {
        return Err(invalid_bound(
            "repro.actions",
            "has too many actions",
            repro.actions.len() as u64,
            REPRO_ACTIONS_MAX as u64,
        ));
    }
    for (index, action) in repro.actions.iter().enumerate() {
        validate_action(index, action)?;
    }
    Ok(())
}

fn validate_action(index: usize, action: &ReproAction) -> Result<(), RecordsError> {
    let prefix = format!("repro.actions[{index}]");
    if action.tool.is_empty() {
        return Err(invalid(
            format!("{prefix}.tool"),
            "a repro action must name a tool",
        ));
    }
    if action.tool.chars().count() > 64 {
        return Err(invalid_bound(
            format!("{prefix}.tool"),
            "the tool name is longer than the 64-character cap",
            action.tool.chars().count() as u64,
            64,
        ));
    }
    reject_controls(&format!("{prefix}.tool"), &action.tool)?;
    if let Some(expect) = &action.expect {
        if expect.ok == Some(false) {
            return Err(invalid(
                format!("{prefix}.expect.ok"),
                "ok may only be true; omit ok and the expectation instead",
            ));
        }
        for (field, pattern) in [
            ("output_matches", &expect.output_matches),
            ("output_not_matches", &expect.output_not_matches),
        ] {
            let Some(pattern) = pattern else {
                continue;
            };
            let len = pattern.chars().count();
            if len == 0 {
                return Err(invalid(
                    format!("{prefix}.expect.{field}"),
                    "a pattern may not be empty",
                ));
            }
            if len > EXPECT_PATTERN_MAX_CHARS {
                return Err(invalid_bound(
                    format!("{prefix}.expect.{field}"),
                    "the pattern is longer than the pattern cap",
                    len as u64,
                    EXPECT_PATTERN_MAX_CHARS as u64,
                ));
            }
            if let Err(error) = Pattern::compile(pattern) {
                return Err(invalid(
                    format!("{prefix}.expect.{field}"),
                    format!(
                        "the pattern is not a valid case-insensitive regular expression: {error}"
                    ),
                ));
            }
        }
    }
    Ok(())
}
