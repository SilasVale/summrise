//! The one closed envelope vocabulary shared by the Kiln CLI and MCP plugin.
//!
//! V1 is not deployed, so there is exactly one set of `kind` values: no
//! aliases, no legacy spellings. Both `src/bin/kiln.rs` (the producer) and
//! `src/plugin.rs` (the consumer) import these constants, so a drift between
//! the two sides cannot compile.

/// `kiln projects list`.
pub const KIND_PROJECTS: &str = "projects";
/// `kiln preflight --project <id>` (both pass and failure envelopes).
pub const KIND_PREFLIGHT: &str = "preflight";
/// `kiln build start --project <id> ...`.
pub const KIND_BUILD_STARTED: &str = "build_started";
/// `kiln job status --job <id>`.
pub const KIND_JOB_STATUS: &str = "job_status";
/// `kiln job logs --job <id>`.
pub const KIND_JOB_LOGS: &str = "job_logs";
/// `kiln job cancel --job <id>`.
pub const KIND_JOB_CANCEL: &str = "job_cancel";
/// `kiln artifacts list --job <id>`.
pub const KIND_ARTIFACTS: &str = "artifacts";
/// Every protocol-level failure, whichever command produced it.
pub const KIND_ERROR: &str = "error";

/// Largest byte offset the MCP `job.logs` cursor contract accepts (16 MiB).
/// The cursor stays a raw byte offset; reads past EOF return an empty page.
pub const MAX_JOB_LOGS_CURSOR: u64 = 16 * 1024 * 1024;
/// Default `job.logs` page size the plugin forces on the CLI (8 KiB). This
/// keeps a serialized page well inside the broker's 64 KiB output cap even
/// with worst-case JSON escaping, so the CLI's 64 KiB operator default is
/// never inherited by an MCP call that omits `limit`.
pub const MCP_JOB_LOGS_PAGE_BYTES: usize = 8 * 1024;

/// The single additive field on the shared CLI response envelope: the exact
/// `--request-id` the CLI received, echoed on every command that was given
/// one. Both the producer (`src/bin/kiln.rs`) and the consumer (`plugin.rs`)
/// use this name, so a spelling drift cannot compile.
pub const FIELD_REQUEST_ID: &str = "request_id";

/// Stamps the request id onto an already-encoded CLI envelope.
///
/// The field is optional: a command invoked without `--request-id` leaves it
/// out. The value is copied verbatim from the parsed argv; it is never derived
/// from, or printed alongside, any command output or response body.
pub fn stamp_request_id(envelope: &mut serde_json::Value, request_id: Option<&str>) {
    if let (Some(object), Some(id)) = (envelope.as_object_mut(), request_id) {
        object.insert(
            FIELD_REQUEST_ID.to_owned(),
            serde_json::Value::String(id.to_owned()),
        );
    }
}

/// Whether `kind` is one of the eight canonical kinds above.
pub fn is_known_kind(kind: &str) -> bool {
    matches!(
        kind,
        KIND_PROJECTS
            | KIND_PREFLIGHT
            | KIND_BUILD_STARTED
            | KIND_JOB_STATUS
            | KIND_JOB_LOGS
            | KIND_JOB_CANCEL
            | KIND_ARTIFACTS
            | KIND_ERROR
    )
}

/// Whether `code` is a safe typed failure code: `^[a-z][a-z0-9_]{0,63}$`.
pub fn is_error_code(code: &str) -> bool {
    let mut bytes = code.bytes();
    match bytes.next() {
        Some(b'a'..=b'z') => {}
        _ => return false,
    }
    code.len() <= 64
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_vocabulary_and_code_shape() {
        for kind in [
            KIND_PROJECTS,
            KIND_PREFLIGHT,
            KIND_BUILD_STARTED,
            KIND_JOB_STATUS,
            KIND_JOB_LOGS,
            KIND_JOB_CANCEL,
            KIND_ARTIFACTS,
            KIND_ERROR,
        ] {
            assert!(is_known_kind(kind), "{kind}");
        }
        assert!(!is_known_kind("build"));
        assert!(!is_known_kind("job"));
        assert!(!is_known_kind(""));

        assert!(is_error_code("not_found"));
        assert!(is_error_code("a"));
        assert!(!is_error_code("NotFound"));
        assert!(!is_error_code("1bad"));
        assert!(!is_error_code("with-dash"));
        assert!(!is_error_code(""));
        assert!(!is_error_code(&"a".repeat(65)));
        assert!(is_error_code(&"a".repeat(64)));
    }

    /// The typed failure codes crossing the CLI/MCP boundary must stay inside
    /// the closed grammar, and `unknown_state` (the code emitted for an
    /// unknown job or cancellation state) must be a member of it. This is a
    /// pure function check: it compiles and behaves the same on every target.
    #[test]
    fn error_code_grammar_admits_unknown_state_but_no_other_shape() {
        let max = "z".repeat(64);
        let too_long = "a".repeat(65);
        for code in [
            "unknown_state",
            "not_found",
            "wrong_target",
            "a",
            "a0",
            "a_b",
            max.as_str(),
        ] {
            assert!(is_error_code(code), "expected valid: {code}");
        }
        for code in [
            "",
            "0lead",
            "_lead",
            "Unknown_State",
            "unknown-state",
            "unknown state",
            "ünknown",
            too_long.as_str(),
        ] {
            assert!(!is_error_code(code), "expected invalid: {code}");
        }
    }
}
