//! The `re.fullmatch` subset the finalize validators use: character class,
//! hex, version and repository forms, plus the string getter that feeds
//! them. Extracted verbatim from `finalize_validate.rs` as a split cut;
//! the parent module header keeps the pack/deviation register. Every entry
//! is `pub(super)` because the config and authority validators call them.

use serde_json::Value;

use super::py_value::get;
use super::FinalizeValidateError;

pub(super) fn get_str_for_regex(
    object: &Value,
    key: &str,
) -> Result<String, FinalizeValidateError> {
    match get(object, key) {
        None => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(FinalizeValidateError::Generic),
    }
}

pub(super) fn fullmatch_char_class(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

pub(super) fn fullmatch_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .chars()
            .all(|ch| ch.is_ascii_digit() || ('a'..='f').contains(&ch))
}

pub(super) fn fullmatch_version(text: &str) -> bool {
    let mut parts = text.split('.');
    let count = 3;
    for _ in 0..count {
        let Some(part) = parts.next() else {
            return false;
        };
        let valid = match part {
            "0" => true,
            _ => {
                !part.is_empty()
                    && part.as_bytes()[0] != b'0'
                    && part.chars().all(|ch| ch.is_ascii_digit())
            }
        };
        if !valid {
            return false;
        }
    }
    parts.next().is_none()
}

pub(super) fn fullmatch_repository(text: &str) -> bool {
    let Some((left, right)) = text.split_once('/') else {
        return false;
    };
    fullmatch_char_class(left) && fullmatch_char_class(right)
}
