//! Tool-verb parity: the Rust `tool_verb` arm parser and brace walk, the
//! shared verb table, and the cross-check against the JS table and the
//! required verb list. Extracted verbatim from `activity_contract.rs` as
//! the fifth split cut (after `pattern`, `source_guard`, `schema_check`
//! and `fixture_check`); the parent header keeps the deviation register
//! (C-S5-6 is the naive brace counting pinned here).
//!
//! `check_tool_verb_parity` is the entry the run calls; the items the
//! parent's test module pins are exposed to it. `skip_ws` comes from the
//! sibling `source_guard`.

use std::collections::HashMap;

use super::fail;
use super::source_guard::skip_ws;

pub(super) const TOOL_VERBS: [(&str, &str); 24] = [
    ("runs.exec", "run a command"),
    ("runs.get", "read a run"),
    ("runs.list", "list runs"),
    ("runs.status", "check a run's status"),
    ("forward.add", "add a forward rule"),
    ("forward.remove", "remove a forward rule"),
    ("forward.list", "list forward rules"),
    ("terminal.open", "open a terminal"),
    ("terminal.create", "open a terminal"),
    ("terminal.write", "type into a terminal"),
    ("terminal.read", "read a terminal"),
    ("terminal.close", "close a terminal"),
    ("files.read", "read a file"),
    ("files.write", "write a file"),
    ("files.list", "list files"),
    ("screen.capture", "look at the screen"),
    ("state.get", "read device state"),
    ("browser.open", "open a browser"),
    ("browser.navigate", "navigate a browser"),
    ("monitor.add", "watch an endpoint"),
    ("monitor.list", "list watches"),
    ("monitor.probe", "probe an endpoint"),
    ("monitor.remove", "stop watching an endpoint"),
    ("monitor.status", "read a watch's status"),
];
// Exact strings shared byte-for-byte with activity_contract.rs::tool_verb.
pub(super) const REQUIRED_TOOL_VERBS: [(&str, &str); 14] = [
    ("runs.exec", "run a command"),
    ("runs.list", "list runs"),
    ("runs.get", "read a run"),
    ("runs.status", "check a run's status"),
    ("forward.add", "add a forward rule"),
    ("forward.remove", "remove a forward rule"),
    ("forward.list", "list forward rules"),
    ("monitor.add", "watch an endpoint"),
    ("monitor.remove", "stop watching an endpoint"),
    ("monitor.list", "list watches"),
    ("monitor.probe", "probe an endpoint"),
    ("monitor.status", "read a watch's status"),
    ("screen.capture", "look at the screen"),
    ("state.get", "read device state"),
];

pub(super) fn rust_tool_verb_map(source: &str) -> Result<HashMap<String, String>, String> {
    let Some(start) = source.find("fn tool_verb(") else {
        return Err(fail(
            "activity_contract.rs",
            "tool_verb function is missing",
        ));
    };
    let chars: Vec<char> = source.chars().collect();
    // Byte index of `start` converted to a char index.
    let start_char = source[..start].chars().count();
    let Some(open) = (start_char..chars.len()).find(|&i| chars[i] == '{') else {
        return Err(fail("activity_contract.rs", "unclosed tool_verb function"));
    };
    // C-S5-6: naive brace counting on the unstripped source.
    let mut depth: i64 = 0;
    let mut end: Option<usize> = None;
    for (index, &ch) in chars.iter().enumerate().skip(open) {
        if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                end = Some(index);
                break;
            }
        }
    }
    let Some(end) = end else {
        return Err(fail("activity_contract.rs", "unclosed tool_verb function"));
    };
    let body: Vec<char> = chars[open..=end].to_vec();
    let mut verbs: HashMap<String, String> = HashMap::new();
    let mut i = 0usize;
    while i < body.len() {
        if body[i] != '"' {
            i += 1;
            continue;
        }
        match parse_verb_arm(&body, i) {
            Some((names, value, next)) => {
                for name in names {
                    verbs.insert(name, value.clone());
                }
                i = next;
            }
            None => i += 1,
        }
    }
    Ok(verbs)
}

fn parse_verb_arm(body: &[char], start: usize) -> Option<(Vec<String>, String, usize)> {
    let mut i = start;
    let mut names: Vec<String> = Vec::new();
    loop {
        if body.get(i) != Some(&'"') {
            return None;
        }
        let content_start = i + 1;
        let mut j = content_start;
        while j < body.len() && body[j] != '"' {
            j += 1;
        }
        if j >= body.len() || j == content_start {
            return None;
        }
        names.push(body[content_start..j].iter().collect());
        i = j + 1;
        i = skip_ws(body, i);
        if body.get(i) == Some(&'|') {
            i += 1;
            i = skip_ws(body, i);
            continue;
        }
        break;
    }
    if !body[i..].starts_with(&['=', '>']) {
        return None;
    }
    i += 2;
    i = skip_ws(body, i);
    if body.get(i) != Some(&'"') {
        return None;
    }
    let value_start = i + 1;
    let mut j = value_start;
    while j < body.len() && body[j] != '"' {
        j += 1;
    }
    if j >= body.len() {
        return None;
    }
    let value: String = body[value_start..j].iter().collect();
    Some((names, value, j + 1))
}

pub(super) fn check_tool_verb_parity(source: &str) -> Result<usize, String> {
    let rust_verbs = rust_tool_verb_map(source)?;
    let js_verbs: HashMap<&str, &str> = TOOL_VERBS.iter().copied().collect();
    for (tool, expected) in REQUIRED_TOOL_VERBS {
        if js_verbs.get(tool) != Some(&expected) {
            return Err(fail(
                "check-activity-contract.mjs",
                &format!("toolVerbs '{tool}' must be '{expected}'"),
            ));
        }
        if rust_verbs.get(tool).map(String::as_str) != Some(expected) {
            return Err(fail(
                "activity_contract.rs",
                &format!("tool_verb '{tool}' must be '{expected}'"),
            ));
        }
    }
    Ok(REQUIRED_TOOL_VERBS.len())
}
