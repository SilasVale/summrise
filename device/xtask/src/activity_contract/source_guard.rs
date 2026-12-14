//! The production source guard (`checkImports` port) and the Rust source
//! scanner it sits on: comment/literal stripping, `#[cfg(test)]` module
//! removal, use-tree walking, and the identifier/path tables. Extracted
//! verbatim from `activity_contract.rs` as the second split cut (the
//! `pattern` matcher was the first); the parent header keeps the
//! deviation register.
//!
//! Only the entry points the parent still calls cross this seam:
//! `check_imports` (the run) and `skip_ws` (the tool-verb parity
//! parser). `reader_writer_methods_hit` and the two tables the parent's
//! test module pins are exposed to it; everything else stays private.

use std::collections::HashSet;

use super::fail;
use super::js_value::js_trim;
use super::pattern::{is_js_line_terminator, is_js_space};

pub(super) const ALLOWED_STD_MODULES: [&str; 16] = [
    "collections",
    "cmp",
    "convert",
    "error",
    "fmt",
    "iter",
    "marker",
    "mem",
    "num",
    "ops",
    "option",
    "result",
    "slice",
    "str",
    "string",
    "vec",
];
const SAFE_PATH_ROOTS: [&str; 6] = ["Self", "String", "Option", "Result", "Vec", "str"];
pub(super) const FORBIDDEN_IDENTIFIERS: [&str; 19] = [
    "panel_token",
    "PanelFacts",
    "AppState",
    "Audit",
    "PtyRegistry",
    "BrowserRegistry",
    "TxnRegistry",
    "Holder",
    "Grant",
    "maud",
    "axum",
    "tokio",
    "chrono",
    "summrise_ui",
    "SystemTime",
    "Instant",
    "Local",
    "Utc",
    "TZ",
];
const READER_WRITER_IDENTIFIERS: [&str; 7] = [
    "from_reader",
    "to_writer",
    "read_to_string",
    "read_to_end",
    "read_line",
    "BufReader",
    "BufWriter",
];
const READER_WRITER_METHODS: [&str; 5] = ["read", "read_exact", "write", "write_all", "flush"];
const ENV_WORDS: [&str; 5] = ["getenv", "setenv", "localtime", "gmtime", "tzset"];

// ─── production source scanning (strip / cfg(test) / checkImports) ──────────

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn mask_range(chars: &mut [char], start: usize, end: usize) {
    for slot in chars.iter_mut().skip(start).take(end.saturating_sub(start)) {
        if *slot != '\n' && *slot != '\r' {
            *slot = ' ';
        }
    }
}

fn find_subslice(chars: &[char], needle: &[char], from: usize) -> Option<usize> {
    if needle.is_empty() || chars.len() < needle.len() {
        return None;
    }
    (from..=chars.len() - needle.len()).find(|&start| &chars[start..start + needle.len()] == needle)
}

fn strip_rust_comments_and_literals(source: &str) -> String {
    let mut code: Vec<char> = source.chars().collect();
    let mut index = 0usize;
    while index < code.len() {
        if code[index..].starts_with(&['/', '/']) {
            let stop = (index + 2..code.len())
                .find(|&i| code[i] == '\n')
                .unwrap_or(code.len());
            mask_range(&mut code, index, stop);
            index = stop;
            continue;
        }
        if code[index..].starts_with(&['/', '*']) {
            let start = index;
            let mut depth: i64 = 1;
            index += 2;
            while index < code.len() && depth > 0 {
                if code[index..].starts_with(&['/', '*']) {
                    depth += 1;
                    index += 2;
                } else if code[index..].starts_with(&['*', '/']) {
                    depth -= 1;
                    index += 2;
                } else {
                    index += 1;
                }
            }
            mask_range(&mut code, start, index);
            continue;
        }
        if let Some(end) = match_raw_string(&code, index) {
            mask_range(&mut code, index, end);
            index = end;
            continue;
        }
        if code[index] == '"' {
            let start = index;
            index += 1;
            while index < code.len() {
                if code[index] == '\\' {
                    index += 2;
                } else if code[index] == '"' {
                    index += 1;
                    break;
                } else {
                    index += 1;
                }
            }
            let end = index.min(code.len());
            mask_range(&mut code, start, end);
            index = end;
            continue;
        }
        if let Some(length) = match_char_literal(&code, index) {
            mask_range(&mut code, index, index + length);
            index += length;
            continue;
        }
        index += 1;
    }
    code.into_iter().collect()
}

fn match_raw_string(code: &[char], index: usize) -> Option<usize> {
    let mut cursor = index;
    if code.get(cursor) == Some(&'b') {
        cursor += 1;
    }
    if code.get(cursor) != Some(&'r') {
        return None;
    }
    cursor += 1;
    let mut hashes = 0usize;
    while code.get(cursor + hashes) == Some(&'#') {
        hashes += 1;
    }
    if hashes > 255 {
        return None;
    }
    if index > 0 && is_word_char(code[index - 1]) {
        return None;
    }
    let opening_end = cursor + hashes;
    if code.get(opening_end) != Some(&'"') {
        return None;
    }
    let mut terminator = vec!['"'];
    terminator.extend(std::iter::repeat_n('#', hashes));
    match find_subslice(code, &terminator, opening_end + 1) {
        Some(close) => Some(close + terminator.len()),
        None => Some(code.len()),
    }
}

fn match_char_literal(code: &[char], index: usize) -> Option<usize> {
    if code.get(index) != Some(&'\'') {
        return None;
    }
    let first = *code.get(index + 1)?;
    if first == '\\' {
        let escaped = *code.get(index + 2)?;
        if is_js_line_terminator(escaped) {
            return None;
        }
        if code.get(index + 3) == Some(&'\'') {
            Some(4)
        } else {
            None
        }
    } else if first != '\'' {
        if code.get(index + 2) == Some(&'\'') {
            Some(3)
        } else {
            None
        }
    } else {
        None
    }
}

pub(super) fn skip_ws(chars: &[char], mut index: usize) -> usize {
    while index < chars.len() && chars[index].is_whitespace() {
        index += 1;
    }
    index
}

fn match_cfg_test_module(code: &[char], start: usize) -> Option<usize> {
    let mut i = start;
    if code.get(i) != Some(&'#') {
        return None;
    }
    i += 1;
    i = skip_ws(code, i);
    if code.get(i) != Some(&'[') {
        return None;
    }
    i += 1;
    i = skip_ws(code, i);
    if !code[i..].starts_with(&['c', 'f', 'g']) {
        return None;
    }
    i += 3;
    i = skip_ws(code, i);
    if code.get(i) != Some(&'(') {
        return None;
    }
    i += 1;
    i = skip_ws(code, i);
    if !code[i..].starts_with(&['t', 'e', 's', 't']) {
        return None;
    }
    i += 4;
    i = skip_ws(code, i);
    if code.get(i) != Some(&')') {
        return None;
    }
    i += 1;
    i = skip_ws(code, i);
    if code.get(i) != Some(&']') {
        return None;
    }
    i += 1;
    i = skip_ws(code, i);
    // Optional `pub` / `pub(...)` followed by at least one whitespace.
    if code[i..].starts_with(&['p', 'u', 'b']) {
        let after_pub = i + 3;
        let next = code.get(after_pub).copied();
        if next.is_some_and(|c| c.is_whitespace()) {
            i = skip_ws(code, after_pub);
        } else if next == Some('(') {
            let mut j = after_pub + 1;
            while j < code.len() && code[j] != ')' {
                j += 1;
            }
            if j >= code.len() {
                return None;
            }
            let after_paren = j + 1;
            if !code.get(after_paren).is_some_and(|c| c.is_whitespace()) {
                return None;
            }
            i = skip_ws(code, after_paren);
        } else {
            return None;
        }
    }
    if !code[i..].starts_with(&['m', 'o', 'd']) {
        return None;
    }
    i += 3;
    if !code.get(i).is_some_and(|c| c.is_whitespace()) {
        return None;
    }
    i = skip_ws(code, i);
    if !code.get(i).is_some_and(|&c| is_ident_start(c)) {
        return None;
    }
    while code.get(i).is_some_and(|&c| is_word_char(c)) {
        i += 1;
    }
    i = skip_ws(code, i);
    if code.get(i) != Some(&'{') {
        return None;
    }
    Some(i + 1)
}

fn strip_cfg_test_modules(code_text: &str) -> Result<String, String> {
    let mut code: Vec<char> = code_text.chars().collect();
    let mut search_from = 0usize;
    while search_from < code.len() {
        let mut found: Option<(usize, usize)> = None;
        let mut probe = search_from;
        while probe < code.len() {
            if code[probe] == '#' {
                if let Some(end) = match_cfg_test_module(&code, probe) {
                    found = Some((probe, end));
                    break;
                }
            }
            probe += 1;
        }
        let Some((match_start, match_end)) = found else {
            break;
        };
        let open = match_end - 1;
        let mut depth: i64 = 1;
        let mut index = open + 1;
        while index < code.len() && depth > 0 {
            if code[index] == '{' {
                depth += 1;
            } else if code[index] == '}' {
                depth -= 1;
            }
            index += 1;
        }
        if depth != 0 {
            return Err(fail("source", "unclosed #[cfg(test)] module"));
        }
        mask_range(&mut code, match_start, index);
        search_from = index;
    }
    Ok(code.into_iter().collect())
}

fn split_top_level(text: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut start = 0usize;
    let (mut braces, mut parentheses, mut brackets): (i64, i64, i64) = (0, 0, 0);
    let chars: Vec<char> = text.chars().collect();
    for (char_index, character) in chars.iter().enumerate() {
        match character {
            '{' => braces += 1,
            '}' => braces -= 1,
            '(' => parentheses += 1,
            ')' => parentheses -= 1,
            '[' => brackets += 1,
            ']' => brackets -= 1,
            ',' if braces == 0 && parentheses == 0 && brackets == 0 => {
                parts.push(chars[start..char_index].iter().collect());
                start = char_index + 1;
            }
            _ => {}
        }
    }
    parts.push(chars[start..].iter().collect());
    parts
}

#[derive(Debug)]
struct IdentToken {
    start: usize,
    end: usize,
    text: String,
}

fn identifier_tokens(chars: &[char]) -> Vec<IdentToken> {
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        if is_ident_start(chars[i]) && (i == 0 || !is_word_char(chars[i - 1])) {
            let start = i;
            while i < chars.len() && is_word_char(chars[i]) {
                i += 1;
            }
            tokens.push(IdentToken {
                start,
                end: i,
                text: chars[start..i].iter().collect(),
            });
        } else {
            i += 1;
        }
    }
    tokens
}

fn split_as_alias(value: &str) -> Vec<String> {
    let chars: Vec<char> = value.chars().collect();
    let mut parts: Vec<String> = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            let ws_start = i;
            let mut j = i;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if chars[j..].starts_with(&['a', 's']) {
                let after_as = j + 2;
                if after_as < chars.len() && chars[after_as].is_whitespace() {
                    let mut k = after_as;
                    while k < chars.len() && chars[k].is_whitespace() {
                        k += 1;
                    }
                    parts.push(chars[start..ws_start].iter().collect());
                    start = k;
                    i = k;
                    continue;
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    parts.push(chars[start..].iter().collect());
    parts
}

fn normalize_double_colons(code: &str) -> String {
    let chars: Vec<char> = code.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0usize;
    while i < chars.len() {
        let mut j = i;
        while j < chars.len() && chars[j].is_whitespace() {
            j += 1;
        }
        if j + 1 < chars.len() && chars[j] == ':' && chars[j + 1] == ':' {
            let mut k = j + 2;
            while k < chars.len() && chars[k].is_whitespace() {
                k += 1;
            }
            out.push(':');
            out.push(':');
            i = k;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out.into_iter().collect()
}

struct ImportChecker {
    file_name: String,
    declarations: HashSet<String>,
    imported_names: HashSet<String>,
}

impl ImportChecker {
    fn deny(&self, message: &str) -> String {
        fail(&self.file_name, &format!("denied: {message}"))
    }

    fn check_path(&self, path: &str) -> Result<(), String> {
        let parts: Vec<&str> = path.split("::").filter(|part| !part.is_empty()).collect();
        let root = parts.first().copied();
        match root {
            Some("crate") | Some("super") => {
                Err(self.deny(&format!("parent/crate path '{path}' is forbidden")))
            }
            Some(found)
                if found == "self"
                    || SAFE_PATH_ROOTS.contains(&found)
                    || self.declarations.contains(found)
                    || self.imported_names.contains(found) =>
            {
                Ok(())
            }
            Some("std") => {
                let module = parts.get(1).copied().unwrap_or("(root)");
                if ALLOWED_STD_MODULES.contains(&module) {
                    Ok(())
                } else {
                    Err(self.deny(&format!("std module '{module}' is not allowlisted")))
                }
            }
            Some("serde") | Some("serde_json") => Ok(()),
            _ => Err(self.deny(&format!(
                "external path root '{}' is not allowlisted",
                root.unwrap_or("undefined")
            ))),
        }
    }

    fn parse_use_tree(&mut self, tree: &str, prefix: &str, path: &str) -> Result<(), String> {
        let value = js_trim(tree);
        if value.is_empty() {
            return Err(fail(path, "empty use tree"));
        }
        if let Some(open) = value.find('{') {
            if !value.ends_with('}') {
                return Err(fail(path, "malformed use tree"));
            }
            let mut base = js_trim(&value[..open]).to_string();
            if let Some(stripped) = base.strip_suffix("::") {
                base = stripped.to_string();
            }
            if let Some(stripped) = base.strip_prefix("::") {
                base = stripped.to_string();
            }
            let full = if prefix.is_empty() {
                base.clone()
            } else {
                format!("{prefix}::{base}")
            };
            let grouped_std_root = prefix.is_empty() && base == "std";
            if !grouped_std_root {
                self.check_path(&full)?;
            }
            let inner = &value[open + 1..value.len() - 1];
            for child in split_top_level(inner) {
                self.parse_use_tree(&child, &full, path)?;
            }
            return Ok(());
        }
        let alias_parts = split_as_alias(value);
        let mut without_alias = js_trim(&alias_parts[0]).to_string();
        if let Some(stripped) = without_alias.strip_prefix("::") {
            without_alias = stripped.to_string();
        }
        let full = if without_alias == "self" && !prefix.is_empty() {
            prefix.to_string()
        } else if !prefix.is_empty() {
            format!("{prefix}::{without_alias}")
        } else {
            without_alias
        };
        self.check_path(&full)?;
        let imported_name = if alias_parts.len() > 1 {
            js_trim(&alias_parts[1]).to_string()
        } else {
            full.split("::").last().unwrap_or("").to_string()
        };
        let imported_root = full.split("::").next().unwrap_or("");
        let untrusted_alias =
            alias_parts.len() > 1 && ["std", "serde", "serde_json"].contains(&imported_root);
        if !imported_name.is_empty() && imported_name != "*" && !untrusted_alias {
            self.imported_names.insert(imported_name);
        }
        Ok(())
    }
}

pub(super) fn reader_writer_methods_hit(code: &str) -> bool {
    let chars: Vec<char> = code.chars().collect();
    for i in 0..chars.len() {
        if chars[i] != '.' {
            continue;
        }
        // Source regex `/\.\s*(?:read|...)\s*\(/` (mjs:40): the dot
        // anchors the match (pre-dot whitespace is irrelevant), JS
        // `\s*` after the dot and before `(` are skipped, and the
        // method name is compared in full (see the module register).
        let mut name_start = i + 1;
        while name_start < chars.len() && is_js_space(chars[name_start]) {
            name_start += 1;
        }
        if name_start >= chars.len() || !is_ident_start(chars[name_start]) {
            continue;
        }
        let mut end = name_start;
        while end < chars.len() && is_word_char(chars[end]) {
            end += 1;
        }
        let name: String = chars[name_start..end].iter().collect();
        let mut paren = end;
        while paren < chars.len() && is_js_space(chars[paren]) {
            paren += 1;
        }
        if READER_WRITER_METHODS.contains(&name.as_str()) && chars.get(paren) == Some(&'(') {
            return true;
        }
    }
    false
}

fn source_inclusion_hit(code: &str) -> bool {
    let chars: Vec<char> = code.chars().collect();
    let needle = ['i', 'n', 'c', 'l', 'u', 'd', 'e'];
    let mut search = 0usize;
    while let Some(start) = find_subslice(&chars, &needle, search) {
        search = start + 1;
        let boundary = if start >= 2 && chars[start - 2] == 'r' && chars[start - 1] == '#' {
            start - 2 == 0 || !is_word_char(chars[start - 3])
        } else {
            start == 0 || !is_word_char(chars[start - 1])
        };
        if !boundary {
            continue;
        }
        let mut end = start;
        while end < chars.len() && is_word_char(chars[end]) {
            end += 1;
        }
        let token: String = chars[start..end].iter().collect();
        let token_ok = token == "include"
            || (token.starts_with("include_")
                && token
                    .chars()
                    .nth("include_".len())
                    .is_some_and(is_ident_start));
        if !token_ok {
            continue;
        }
        let after = skip_ws(&chars, end);
        if chars.get(after) == Some(&'!') {
            return true;
        }
    }
    false
}

fn path_attributes_hit(code: &str) -> bool {
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] != '#' {
            i += 1;
            continue;
        }
        let mut j = skip_ws(&chars, i + 1);
        if chars.get(j) != Some(&'[') {
            i = j.max(i + 1);
            continue;
        }
        j += 1;
        let content_start = j;
        while j < chars.len() && chars[j] != ']' {
            j += 1;
        }
        if j >= chars.len() {
            return false;
        }
        let content = &chars[content_start..j];
        let mut t = 0usize;
        while t + 4 <= content.len() {
            if content[t..t + 4] == ['p', 'a', 't', 'h'] {
                let boundary = t == 0 || !is_word_char(content[t - 1]);
                if boundary {
                    let after = skip_ws(content, t + 4);
                    if content.get(after) == Some(&'=') {
                        return true;
                    }
                }
            }
            t += 1;
        }
        i = j + 1;
    }
    false
}

fn env_macro_hit(chars: &[char], tokens: &[IdentToken]) -> bool {
    tokens.iter().any(|token| {
        (token.text == "env" || token.text == "option_env")
            && chars.get(skip_ws(chars, token.end)) == Some(&'!')
    })
}

pub(super) fn check_imports(source: &str, file_name: &str) -> Result<usize, String> {
    let stripped = strip_rust_comments_and_literals(source);
    let stripped = strip_cfg_test_modules(&stripped)?;
    let code = normalize_double_colons(&stripped);
    let chars: Vec<char> = code.chars().collect();
    let tokens = identifier_tokens(&chars);
    let token_texts: HashSet<&str> = tokens.iter().map(|t| t.text.as_str()).collect();

    let mut declarations: HashSet<String> = HashSet::new();
    let declaration_keywords = [
        "struct", "enum", "trait", "type", "mod", "fn", "const", "static",
    ];
    let mut token_index = 0usize;
    while token_index < tokens.len() {
        let token = &tokens[token_index];
        if declaration_keywords.contains(&token.text.as_str()) {
            if let Some(next) = tokens.get(token_index + 1) {
                let between = &chars[token.end..next.start];
                if !between.is_empty() && between.iter().all(|c| c.is_whitespace()) {
                    declarations.insert(next.text.clone());
                    token_index += 2;
                    continue;
                }
            }
        }
        token_index += 1;
    }

    let mut checker = ImportChecker {
        file_name: file_name.to_string(),
        declarations,
        imported_names: HashSet::new(),
    };

    // Collect `use ...;` statements first (regex matchAll semantics),
    // then parse them in order so imported names accumulate.
    let mut uses: Vec<(usize, usize, String)> = Vec::new();
    let mut scan = 0usize;
    while scan < tokens.len() {
        let token = &tokens[scan];
        if token.text == "use" {
            let after = token.end;
            if chars.get(after).is_some_and(|c| c.is_whitespace()) {
                if let Some(semi) = (after..chars.len()).find(|&i| chars[i] == ';') {
                    let capture: String = chars[after..semi].iter().collect();
                    uses.push((token.start, semi + 1, capture));
                    // Advance the token scan past this statement.
                    while scan < tokens.len() && tokens[scan].start < semi + 1 {
                        scan += 1;
                    }
                    continue;
                }
            }
        }
        scan += 1;
    }
    let use_path = format!("{file_name}:use");
    for (_, _, capture) in &uses {
        checker.parse_use_tree(capture, "", &use_path)?;
    }

    for identifier in FORBIDDEN_IDENTIFIERS {
        if token_texts.contains(identifier) {
            return Err(checker.deny(&format!("forbidden identifier '{identifier}'")));
        }
    }
    let reader_writer_idents_hit = READER_WRITER_IDENTIFIERS
        .iter()
        .any(|word| token_texts.contains(word));
    if reader_writer_idents_hit || reader_writer_methods_hit(&code) {
        return Err(checker.deny("reader/writer I/O helpers are forbidden"));
    }
    if source_inclusion_hit(&code) {
        return Err(checker.deny("source/file inclusion macros are forbidden"));
    }
    if path_attributes_hit(&code) {
        return Err(checker.deny("#[path] attributes are forbidden"));
    }
    let env_words_hit = ENV_WORDS.iter().any(|word| token_texts.contains(word));
    if env_macro_hit(&chars, &tokens) || env_words_hit {
        return Err(checker.deny("environment/timezone access is forbidden"));
    }

    let mut masked: Vec<char> = chars.clone();
    for (start, end, _) in &uses {
        mask_range(&mut masked, *start, *end);
    }
    let masked_tokens = identifier_tokens(&masked);
    for token in &masked_tokens {
        if masked[token.end..].starts_with(&[':', ':']) {
            checker.check_path(&token.text)?;
        }
    }
    Ok(uses.len())
}
