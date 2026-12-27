//! The stable exit codes and the one JSON error shape every subcommand shares.
//!
//! 0 done, 2 usage, 3 refused/not found/mismatch, 4 OS/API failure or timeout. A handler returns
//! either a JSON object (which gets `ok:true` added) or a [`CliError`] (which becomes
//! `{"ok":false,"error":{"code":"...","message":"..."}}` plus any extra fields the command names).

use serde_json::{json, Map, Value};

pub const EXIT_OK: i32 = 0;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_REFUSED: i32 = 3;
pub const EXIT_FAILURE: i32 = 4;

/// One command failure with the exit code it maps to.
#[derive(Debug, Clone)]
pub struct CliError {
    pub exit: i32,
    pub code: String,
    pub message: String,
    /// Additional top-level fields the command's contract names (for example `killed` and
    /// `failed` on a partially failed `proc kill`). They are merged into the error document.
    pub extra: Option<Map<String, Value>>,
}

impl CliError {
    pub fn new(exit: i32, code: impl Into<String>, message: impl Into<String>) -> Self {
        CliError {
            exit,
            code: code.into(),
            message: message.into(),
            extra: None,
        }
    }

    /// Exit 2: the caller asked for something the contract does not allow.
    pub fn usage(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(EXIT_USAGE, code, message)
    }

    /// Exit 3: refused, absent, mismatched or not found.
    pub fn refused(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(EXIT_REFUSED, code, message)
    }

    /// Exit 4: an OS/API failure or a timeout.
    pub fn failure(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(EXIT_FAILURE, code, message)
    }

    /// Exit 4 for a Windows-only command executed by a non-Windows build.
    pub fn unsupported(command: &str) -> Self {
        Self::new(
            EXIT_FAILURE,
            "unsupported_platform",
            format!(
                "{command} is implemented with Windows APIs and is not available on {}",
                std::env::consts::OS
            ),
        )
    }

    /// Attach extra top-level fields (an object) to the error document.
    pub fn with_extra(mut self, extra: Value) -> Self {
        if let Value::Object(map) = extra {
            if self.extra.is_none() {
                self.extra = Some(Map::new());
            }
            if let Some(fields) = self.extra.as_mut() {
                for (key, value) in map {
                    fields.insert(key, value);
                }
            }
        }
        self
    }

    /// The document written to stdout for this failure.
    pub fn document(&self) -> Value {
        let mut map = self.extra.clone().unwrap_or_default();
        map.insert("ok".to_owned(), Value::Bool(false));
        map.insert(
            "error".to_owned(),
            json!({ "code": self.code, "message": self.message }),
        );
        Value::Object(map)
    }
}

pub type CliResult<T> = Result<T, CliError>;

/// Add `"ok":true` to a successful document (a non-object becomes `{"ok":true,"value":...}`).
pub fn ok(mut document: Value) -> Value {
    match &mut document {
        Value::Object(map) => {
            map.insert("ok".to_owned(), Value::Bool(true));
            document
        }
        other => json!({ "ok": true, "value": other.take() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_document_merges_extra_and_names_the_code() {
        let error = CliError::refused("not_found", "the task is not registered")
            .with_extra(json!({ "name": "SummriseRepair" }));
        let document = error.document();
        assert_eq!(document["ok"], json!(false));
        assert_eq!(document["error"]["code"], json!("not_found"));
        assert_eq!(
            document["error"]["message"],
            json!("the task is not registered")
        );
        assert_eq!(document["name"], json!("SummriseRepair"));
        assert_eq!(error.exit, 3);
    }

    #[test]
    fn exit_codes_are_stable() {
        assert_eq!(CliError::usage("x", "y").exit, 2);
        assert_eq!(CliError::refused("x", "y").exit, 3);
        assert_eq!(CliError::failure("x", "y").exit, 4);
        assert_eq!(
            CliError::unsupported("task status").code,
            "unsupported_platform"
        );
        assert_eq!(CliError::unsupported("task status").exit, 4);
    }

    #[test]
    fn ok_marks_the_document() {
        let document = ok(json!({ "name": "x" }));
        assert_eq!(document["ok"], json!(true));
        assert_eq!(document["name"], json!("x"));
    }
}
