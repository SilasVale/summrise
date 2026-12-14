//! The exact CLI argv for one tool call: the executable is fixed here, and callers can never
//! supply a path, a shell, an environment override or a profile.

use serde_json::{Map, Value};
use summrise_kiln::envelope::{MAX_JOB_LOGS_CURSOR, MCP_JOB_LOGS_PAGE_BYTES};

use super::request_id::request_id;
use super::tools::{number, string};
use super::ToolSpec;

/// The remote executable prefix, fixed by the broker's profile grant.
const REMOTE_KILN: &str = "/home/zhengsaisi/.local/bin/kiln";

/// Builds the exact CLI argv for a tool call. The executable is fixed here;
/// callers can never supply a path, shell, environment override, or profile.
pub fn argv_for(
    spec: &ToolSpec,
    args: &Map<String, Value>,
    call_token: &str,
) -> Result<Vec<String>, String> {
    let mut argv = vec![REMOTE_KILN.to_owned(), "--json".to_owned()];
    // Computed once: the id placed on the wire is the id every reply is
    // checked against. `build.start` keeps its historic position; the other
    // six tools get the same flag as a shared suffix.
    let sent_id = request_id(args, call_token);
    match spec.name {
        "projects" => argv.extend(["projects".to_owned(), "list".to_owned()]),
        "preflight" => argv.extend([
            "preflight".to_owned(),
            "--project".to_owned(),
            string(args, "project")?.to_owned(),
        ]),
        "build.start" => {
            argv.extend([
                "build".to_owned(),
                "start".to_owned(),
                "--project".to_owned(),
                string(args, "project")?.to_owned(),
                "--request-id".to_owned(),
                sent_id.clone(),
            ]);
            if args.contains_key("package") {
                argv.extend(["--package".to_owned(), string(args, "package")?.to_owned()]);
            }
            if let Some(jobs) = number(args, "jobs") {
                argv.extend(["--jobs".to_owned(), jobs.to_string()]);
            }
        }
        "job.status" => argv.extend([
            "job".to_owned(),
            "status".to_owned(),
            "--job".to_owned(),
            string(args, "job_id")?.to_owned(),
        ]),
        "job.logs" => {
            argv.extend([
                "job".to_owned(),
                "logs".to_owned(),
                "--job".to_owned(),
                string(args, "job_id")?.to_owned(),
            ]);
            if let Some(cursor) = number(args, "cursor") {
                if cursor > MAX_JOB_LOGS_CURSOR {
                    return Err("cursor is out of range".to_owned());
                }
                argv.extend(["--cursor".to_owned(), cursor.to_string()]);
            }
            // The CLI's 64 KiB default is for operators. An MCP call that
            // omits `limit` must get the 8 KiB page instead, or the serialized
            // envelope can trip the broker's output cap.
            let limit = match number(args, "limit") {
                Some(limit) => {
                    if limit == 0 || limit > MCP_JOB_LOGS_PAGE_BYTES as u64 {
                        return Err("limit is out of range".to_owned());
                    }
                    limit
                }
                None => MCP_JOB_LOGS_PAGE_BYTES as u64,
            };
            argv.extend(["--limit".to_owned(), limit.to_string()]);
        }
        "job.cancel" => argv.extend([
            "job".to_owned(),
            "cancel".to_owned(),
            "--job".to_owned(),
            string(args, "job_id")?.to_owned(),
        ]),
        "artifacts" => argv.extend([
            "artifacts".to_owned(),
            "list".to_owned(),
            "--job".to_owned(),
            string(args, "job_id")?.to_owned(),
        ]),
        _ => return Err("unknown tool".to_owned()),
    }
    if spec.name != "build.start" {
        argv.extend(["--request-id".to_owned(), sent_id]);
    }
    Ok(argv)
}
