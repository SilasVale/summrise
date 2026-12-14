//! Template rendering: fill placeholders and refuse any token left over.

use super::types::{read_file, refusal, write_file};
use super::{python_repr, RenderRequest, StageConsoleError};

/// Python `Path.read_text()` universal-newline translation.
pub fn normalize_newlines(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

/// `re.findall(r'__[A-Z0-9_]+__', text)` with the regex engine's greedy
/// match-and-backtrack semantics, deduplicated by the caller's set.
pub fn leftover_tokens(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let is_token_char = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_';
    let mut found = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] != b'_' || bytes[i + 1] != b'_' {
            i += 1;
            continue;
        }
        // Maximal run of token chars after the opening '__'...
        let run_start = i + 2;
        let mut run_end = run_start;
        while run_end < bytes.len() && is_token_char(bytes[run_end]) {
            run_end += 1;
        }
        // ...then backtrack until the closing '__' fits.
        let mut matched: Option<usize> = None;
        let mut end = run_end;
        while end > run_start {
            if end + 1 < bytes.len() && bytes[end] == b'_' && bytes[end + 1] == b'_' {
                matched = Some(end + 2);
                break;
            }
            end -= 1;
        }
        match matched {
            Some(token_end) => {
                found.push(text[i..token_end].to_string());
                i = token_end;
            }
            None => i += 1,
        }
    }
    found
}

/// Fill `__TOKEN__` placeholders and refuse a leftover, in assignment order.
pub fn render(request: &RenderRequest) -> Result<(), StageConsoleError> {
    let raw = read_file(&request.template)?;
    let text = match std::str::from_utf8(&raw) {
        Ok(text) => text.to_string(),
        Err(err) => {
            return Err(StageConsoleError::DecodeFailed {
                path: request.template.clone(),
                valid_up_to: err.valid_up_to(),
            })
        }
    };
    let mut text = normalize_newlines(&text);
    for assignment in &request.set {
        let Some(eq) = assignment.find('=') else {
            return Err(refusal(format!(
                "--set wants KEY=VALUE, got {}",
                python_repr(assignment)
            )));
        };
        let (key, value) = (&assignment[..eq], &assignment[eq + 1..]);
        if key.is_empty() {
            return Err(refusal(format!(
                "--set wants KEY=VALUE, got {}",
                python_repr(assignment)
            )));
        }
        let token = format!("__{key}__");
        text = text.replace(&token, value);
    }
    let leftover: std::collections::BTreeSet<String> = leftover_tokens(&text).into_iter().collect();
    if !leftover.is_empty() {
        let list: Vec<String> = leftover.into_iter().collect();
        return Err(refusal(format!(
            "the rendered {} still has placeholder(s): {}",
            request.out_display,
            list.join(", ")
        )));
    }
    write_file(&request.out, text.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leftover_scanner_matches_regex() {
        let tokens = |s: &str| leftover_tokens(s);
        assert_eq!(tokens("__K__"), ["__K__"]);
        assert_eq!(tokens("x__ABC_123__y"), ["__ABC_123__"]);
        assert_eq!(tokens("__A__B__"), ["__A__B__"]);
        assert_eq!(tokens("___A__"), ["___A__"]);
        assert!(tokens("__abc__").is_empty());
        assert!(tokens("____").is_empty());
        assert!(tokens("__A_B").is_empty());
        assert_eq!(tokens("__A__ __A__"), ["__A__", "__A__"]);
        assert_eq!(tokens("__A___"), ["__A___"]);
    }
    #[test]
    fn newline_translation_matches_read_text() {
        assert_eq!(normalize_newlines("a\r\nb\rc\n"), "a\nb\nc\n");
        assert_eq!(normalize_newlines("plain"), "plain");
        assert_eq!(normalize_newlines("\r\r\n"), "\n\n");
    }
}
