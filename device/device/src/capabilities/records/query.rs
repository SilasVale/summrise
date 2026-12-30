//! Record search, ranking and summaries: lexical tokenization (ASCII words >= 2 characters plus
//! CJK bigrams), case-insensitive matching across title/scenario/steps/verification/notes/tags,
//! and the evidence ordering the design names: relevance, then a successful recent repro, then use
//! count, then update time. Failed loops are never hidden; their state is in the summary.

use serde_json::{json, Value};

use super::wire::Record;

/// Loop evidence derived from `<data>/loops.jsonl` for one record: the latest finished loop and a
/// currently running loop, when any. Produced by the loops capability; records never reads that
/// file itself.
#[derive(Clone, Debug, Default)]
pub struct LoopDerived {
    /// `ok`, `failed`, `stopped` or `interrupted` for the latest finished loop.
    pub last_loop_state: Option<String>,
    /// When the latest finished loop ended.
    pub last_loop_at_ms: Option<i64>,
    /// The full `last_loop` object for `records.get` (`{loop_id, state, failed_iteration?, at_ms,
    /// record_revision}`).
    pub last_loop: Option<Value>,
    /// The `active_loop` object for `records.get` / running summaries.
    pub active_loop: Option<Value>,
}

/// A resolved search/list request.
#[derive(Clone, Debug, Default)]
pub struct SearchQuery {
    /// Free-text query (searched lexically).
    pub query: Option<String>,
    /// Every tag must match (case-insensitive equality).
    pub tags: Vec<String>,
    /// Only records saved under this task id.
    pub task_id: Option<String>,
    /// Keep records updated at or after this time.
    pub from_ms: Option<i64>,
    /// Keep records updated at or before this time.
    pub to_ms: Option<i64>,
    /// Maximum summaries to return.
    pub limit: usize,
    /// `false`: active records; `true`: the recycle bin only.
    pub deleted: bool,
}

/// Lower-case, deduplicated lexical terms: ASCII runs of at least two characters plus CJK bigrams.
/// Punctuation separates runs; `/`, `.`, `-` and `_` stay inside an ASCII run so a command or path
/// (`scripts/check.sh`) is one term.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut ascii = String::new();
    let mut cjk: Vec<char> = Vec::new();
    let flush_ascii = |ascii: &mut String, tokens: &mut Vec<String>| {
        let cleaned = ascii.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        let lowered = cleaned.to_ascii_lowercase();
        if lowered.chars().count() >= 2 {
            tokens.push(lowered);
        }
        ascii.clear();
    };
    let flush_cjk = |cjk: &mut Vec<char>, tokens: &mut Vec<String>| {
        if cjk.len() >= 2 {
            for pair in cjk.windows(2) {
                tokens.push(pair.iter().collect::<String>());
            }
        }
        cjk.clear();
    };
    for c in text.chars() {
        if is_cjk(c) {
            flush_ascii(&mut ascii, &mut tokens);
            cjk.push(c);
        } else if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/') {
            flush_cjk(&mut cjk, &mut tokens);
            ascii.push(c);
        } else {
            flush_ascii(&mut ascii, &mut tokens);
            flush_cjk(&mut cjk, &mut tokens);
        }
    }
    flush_ascii(&mut ascii, &mut tokens);
    flush_cjk(&mut cjk, &mut tokens);
    let mut seen = std::collections::HashSet::new();
    tokens.retain(|token| seen.insert(token.clone()));
    tokens
}

fn is_cjk(c: char) -> bool {
    matches!(
        c,
        '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}'
    )
}

/// The terms a query is matched with: tokenized; a query that yields no term (a single ASCII
/// letter or one CJK character) falls back to itself lowercased so search still means something.
pub fn query_terms(query: &str) -> Vec<String> {
    let mut terms = tokenize(query);
    if terms.is_empty() {
        let lowered = query.trim().to_lowercase();
        if !lowered.is_empty() {
            terms.push(lowered);
        }
    }
    terms
}

fn lower(text: &str) -> String {
    text.to_lowercase()
}

/// Relevance of one record for the terms: weighted matches across title, tags, scenario, steps,
/// verification and notes. 0 means no term matched.
pub fn relevance(record: &Record, terms: &[String]) -> u32 {
    if terms.is_empty() {
        return 0;
    }
    let title = lower(&record.title);
    let scenario = lower(&record.scenario);
    let steps: Vec<String> = record.steps.iter().map(|step| lower(step)).collect();
    let verification = lower(&record.verification);
    let notes = lower(&record.notes);
    let tags: Vec<String> = record.tags.iter().map(|tag| lower(tag)).collect();
    let mut score: u32 = 0;
    for term in terms {
        if title.contains(term.as_str()) {
            score += 6;
        }
        if tags.iter().any(|tag| tag.contains(term.as_str())) {
            score += 4;
        }
        if scenario.contains(term.as_str()) {
            score += 3;
        }
        let step_hits = steps
            .iter()
            .filter(|step| step.contains(term.as_str()))
            .count()
            .min(3);
        score += step_hits as u32 * 2;
        if verification.contains(term.as_str()) {
            score += 2;
        }
        if notes.contains(term.as_str()) {
            score += 1;
        }
    }
    score
}

fn matches_filters(record: &Record, query: &SearchQuery) -> bool {
    if record.deleted != query.deleted {
        return false;
    }
    if let Some(task_id) = &query.task_id {
        if record.task_id.as_deref() != Some(task_id.as_str()) {
            return false;
        }
    }
    if let Some(from) = query.from_ms {
        if record.updated_at_ms < from {
            return false;
        }
    }
    if let Some(to) = query.to_ms {
        if record.updated_at_ms > to {
            return false;
        }
    }
    for wanted in &query.tags {
        let wanted = wanted.trim().to_lowercase();
        if !record
            .tags
            .iter()
            .any(|tag| tag.trim().to_lowercase() == wanted)
        {
            return false;
        }
    }
    true
}

/// Filter `records` for `query` and score the matches, without touching loop evidence. Returns the
/// `(score, record)` pairs and whether a relevance query was active.
pub fn candidates<'a>(
    records: &'a [Record],
    query: &SearchQuery,
) -> (Vec<(u32, &'a Record)>, bool) {
    let terms = query.query.as_deref().map(query_terms).unwrap_or_default();
    let has_query = !terms.is_empty();
    let mut rows: Vec<(u32, &'a Record)> = Vec::new();
    for record in records {
        if !matches_filters(record, query) {
            continue;
        }
        let score = if has_query {
            let score = relevance(record, &terms);
            if score == 0 {
                continue;
            }
            score
        } else {
            0
        };
        rows.push((score, record));
    }
    (rows, has_query)
}

/// Rank owned candidates for `query`, reading loop evidence through `evidence`, and truncate to
/// `query.limit`. The caller clones only the candidates, so a large store's non-matching records
/// are never copied.
pub fn rank(
    candidates: Vec<(u32, Record)>,
    has_query: bool,
    query: &SearchQuery,
    evidence: &dyn Fn(&str) -> LoopDerived,
) -> Vec<(u32, Record, LoopDerived)> {
    let mut rows: Vec<(u32, Record, LoopDerived)> = candidates
        .into_iter()
        .map(|(score, record)| {
            let derived = evidence(&record.id);
            (score, record, derived)
        })
        .collect();
    let ok_rank = |derived: &LoopDerived| -> u8 {
        match derived.last_loop_state.as_deref() {
            Some("ok") => 2,
            _ => 0,
        }
    };
    if has_query {
        rows.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| ok_rank(&b.2).cmp(&ok_rank(&a.2)))
                .then_with(|| b.1.use_count.cmp(&a.1.use_count))
                .then_with(|| b.1.updated_at_ms.cmp(&a.1.updated_at_ms))
                .then_with(|| a.1.id.cmp(&b.1.id))
        });
    } else {
        rows.sort_by(|a, b| {
            b.1.updated_at_ms
                .cmp(&a.1.updated_at_ms)
                .then_with(|| a.1.id.cmp(&b.1.id))
        });
    }
    rows.truncate(query.limit);
    rows
}

/// A bounded one-line preview of `text`, marking a cut with an ellipsis.
pub fn preview(text: &str, max_chars: usize) -> String {
    let flattened: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = flattened.trim();
    let mut out: String = trimmed.chars().take(max_chars).collect();
    if trimmed.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// One summary row for `records.search` / `records.list`, with the derived loop facts.
pub fn summary(record: &Record, derived: &LoopDerived) -> Value {
    json!({
        "id": record.id,
        "title": record.title,
        "scenario_preview": preview(&record.scenario, 160),
        "tags": record.tags,
        "revision": record.revision,
        "source": record.source,
        "author": record.author,
        "use_count": record.use_count,
        "last_used_at_ms": record.last_used_at_ms,
        "updated_at_ms": record.updated_at_ms,
        "task_id": record.task_id,
        "machine_id": record.machine_id,
        "deleted": record.deleted,
        "redacted": record.redacted,
        "has_repro": record.repro.is_some(),
        "last_loop_state": derived.last_loop_state,
        "last_loop_at_ms": derived.last_loop_at_ms,
    })
}

/// One `task.begin` related-record summary: identity, tags, use count, evidence; no step bodies.
pub fn related_summary(record: &Record, derived: &LoopDerived) -> Value {
    json!({
        "id": record.id,
        "title": record.title,
        "tags": record.tags,
        "use_count": record.use_count,
        "last_loop_state": derived.last_loop_state,
        "updated_at_ms": record.updated_at_ms,
    })
}

/// The `records.get` body: the full record plus its derived `last_loop` / `active_loop`.
pub fn full_record(record: &Record, derived: &LoopDerived) -> Value {
    let mut value = serde_json::to_value(record).unwrap_or_else(|_| json!({}));
    if let Value::Object(map) = &mut value {
        map.insert(
            "last_loop".to_owned(),
            derived.last_loop.clone().unwrap_or(Value::Null),
        );
        map.insert(
            "active_loop".to_owned(),
            derived.active_loop.clone().unwrap_or(Value::Null),
        );
    }
    value
}
