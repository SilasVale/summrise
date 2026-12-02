use std::io::Write;
use std::process::ExitCode;

use serde_json::{json, Value};
use summrise_kiln::artifacts::read_manifest;
use summrise_kiln::build::{project_secret_values, state_root, JobStatus};
use summrise_kiln::cli::{load_work_config, run_projects, CliError, CliResult, Response};
use summrise_kiln::envelope::{
    stamp_request_id, KIND_ARTIFACTS, KIND_BUILD_STARTED, KIND_ERROR, KIND_JOB_CANCEL,
    KIND_JOB_LOGS, KIND_JOB_STATUS, KIND_PREFLIGHT, KIND_PROJECTS,
};
use summrise_kiln::logs::{redact_json_value, redact_values, LogPage};
use summrise_kiln::scripts::inspect_preflight;
use summrise_kiln::{cancel_job, job_logs, job_status, start_build, JobRecord, JobStore};

const FALLBACK: &str =
    "{\"ok\":false,\"kind\":\"error\",\"message\":\"kiln failed\",\"code\":\"internal\"}";

fn main() -> ExitCode {
    let args: Vec<String> = match parse_args() {
        Ok(args) => args,
        Err(error) => {
            let value =
                serde_json::to_value(Response::error(&error)).unwrap_or_else(|_| error_json());
            return finish(&value, false);
        }
    };
    // Hidden supervisor: no protocol output, only an exit code.
    if args.len() == 4 && args[0] == "job" && args[1] == "supervise" && args[2] == "--job" {
        let job_id = &args[3];
        let exit_code = match state_root().and_then(|root| {
            JobStore::open(root).map_err(|error| CliError::new(error.code(), error.to_string()))
        }) {
            Ok(store) => summrise_kiln::build::supervise(&store, job_id),
            Err(_) => 1,
        };
        return ExitCode::from(exit_code as u8);
    }
    match dispatch(&args) {
        Ok((value, passed)) => finish(&value, passed),
        Err(error) => {
            let value =
                serde_json::to_value(Response::error(&error)).unwrap_or_else(|_| error_json());
            finish(&value, false)
        }
    }
}

/// Emits the final envelope and derives the exit code from both outcomes.
///
/// A failed write is never reported as success: protocol consumers read stdout, so if the final
/// envelope cannot be written the process exits 1 even when the command itself passed.
fn finish(value: &Value, passed: bool) -> ExitCode {
    if !emit(value) {
        return ExitCode::from(1);
    }
    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn parse_args() -> CliResult<Vec<String>> {
    let mut positional = Vec::new();
    for arg in std::env::args_os().skip(1) {
        let arg = arg.into_string().map_err(|_| usage())?;
        if arg == "--json" {
            continue;
        }
        positional.push(arg);
    }
    Ok(positional)
}

fn error_json() -> Value {
    json!({
        "ok": false,
        "kind": KIND_ERROR,
        "message": "kiln failed",
        "code": "internal",
    })
}

fn store() -> CliResult<JobStore> {
    let root = state_root()?;
    JobStore::open(root).map_err(|error| CliError::new(error.code(), error.to_string()))
}

fn option_value(args: &[String], flag: &str) -> CliResult<Option<String>> {
    let mut found = None;
    let mut index = 0;
    while index < args.len() {
        if args[index] == flag {
            if found.is_some() || index + 1 >= args.len() {
                return Err(usage());
            }
            found = Some(args[index + 1].clone());
            index += 2;
        } else {
            index += 1;
        }
    }
    Ok(found)
}

/// Dispatches one command; the flag says whether the call succeeded.
fn dispatch(args: &[String]) -> CliResult<(Value, bool)> {
    // Every command accepts the optional echo flag; only `build start`
    // requires one, in its own arm. The value is copied verbatim into the
    // envelope and is never derived from command output.
    let echo_request_id = option_value(args, "--request-id")?;
    match args {
        [projects, list, ..] if projects == "projects" && list == "list" => {
            let config = load_work_config()?;
            let projects = run_projects(&config)?;
            let count = projects.len();
            Ok((
                encode(
                    Response::ok(KIND_PROJECTS, format!("{count} project(s)"), projects),
                    echo_request_id.as_deref(),
                )?,
                true,
            ))
        }
        [preflight, rest @ ..] if preflight == "preflight" => {
            let project = option_value(rest, "--project")?.ok_or_else(usage)?;
            let config = load_work_config()?;
            // Configured env values are the CLI's redaction inputs; the plugin
            // boundary cannot know them and stays unchanged.
            let values = project_secret_values(&config, &project);
            let outcome = inspect_preflight(&config, &project)?;
            // Redact the report data and the failure message, never the fixed
            // envelope's `kind`/`code` fields.
            let mut data = serde_json::to_value(&outcome.report)
                .map_err(|_| CliError::new("internal", "kiln could not encode its result"))?;
            redact_json_value(&mut data, &values);
            match outcome.failure {
                None => Ok((
                    encode(
                        Response::ok(KIND_PREFLIGHT, "preflight passed", data),
                        echo_request_id.as_deref(),
                    )?,
                    true,
                )),
                Some(failure) => Ok((
                    encode(
                        Response::failure(
                            KIND_PREFLIGHT,
                            redact_values(&failure.to_string(), &values),
                            failure.code(),
                            data,
                        ),
                        echo_request_id.as_deref(),
                    )?,
                    false,
                )),
            }
        }
        [build, start, rest @ ..] if build == "build" && start == "start" => {
            let project = option_value(rest, "--project")?.ok_or_else(usage)?;
            let package = option_value(rest, "--package")?;
            let jobs = match option_value(rest, "--jobs")? {
                Some(text) => Some(
                    text.parse::<u32>()
                        .map_err(|_| CliError::new("invalid_request", "invalid job request"))?,
                ),
                None => None,
            };
            let request_id = option_value(rest, "--request-id")?.ok_or_else(usage)?;
            let config = load_work_config()?;
            let record = start_build(
                &store()?,
                &config,
                &project,
                package.as_deref(),
                jobs,
                &request_id,
            )?;
            Ok((
                encode(
                    Response::ok(KIND_BUILD_STARTED, "build started", record),
                    echo_request_id.as_deref(),
                )?,
                true,
            ))
        }
        [job, subcommand, rest @ ..] if job == "job" => {
            let job_id = option_value(rest, "--job")?.ok_or_else(usage)?;
            match subcommand.as_str() {
                "status" => {
                    let status: JobStatus = job_status(&store()?, &job_id)?;
                    Ok((
                        encode(
                            Response::ok(KIND_JOB_STATUS, "job status", status),
                            echo_request_id.as_deref(),
                        )?,
                        true,
                    ))
                }
                "logs" => {
                    let cursor = match option_value(rest, "--cursor")? {
                        Some(text) => Some(text.parse::<u64>().map_err(|_| {
                            CliError::new("invalid_request", "invalid job request")
                        })?),
                        None => None,
                    };
                    let limit = match option_value(rest, "--limit")? {
                        Some(text) => Some(text.parse::<usize>().map_err(|_| {
                            CliError::new("invalid_request", "invalid job request")
                        })?),
                        None => None,
                    };
                    let page: LogPage = job_logs(&store()?, &job_id, cursor, limit)?;
                    Ok((
                        encode(
                            Response::ok(KIND_JOB_LOGS, "job logs", page),
                            echo_request_id.as_deref(),
                        )?,
                        true,
                    ))
                }
                "cancel" => {
                    let record: JobRecord = cancel_job(&store()?, &job_id)?;
                    Ok((
                        encode(
                            Response::ok(KIND_JOB_CANCEL, "job cancelled", record),
                            echo_request_id.as_deref(),
                        )?,
                        true,
                    ))
                }
                _ => Err(usage()),
            }
        }
        [artifacts, list, rest @ ..] if artifacts == "artifacts" && list == "list" => {
            let job_id = option_value(rest, "--job")?.ok_or_else(usage)?;
            let store = store()?;
            let found = store
                .get(&job_id)
                .map_err(|error| CliError::new(error.code(), error.to_string()))?;
            if found.is_none() {
                return Err(CliError::new("not_found", "job not found"));
            }
            // read_manifest revalidates every entry and returns a typed
            // InvalidManifest for any forgery. Surface that code verbatim so
            // no unvalidated path or digest can reach an ok:true envelope.
            let manifest = read_manifest(&store.root, &job_id)
                .map_err(|error| CliError::new(error.code(), error.to_string()))?;
            let items: Vec<Value> = manifest
                .entries
                .iter()
                .map(|entry| {
                    json!({
                        "relative_path": entry.relative_path,
                        "len": entry.len,
                        "sha256": entry.sha256,
                    })
                })
                .collect();
            let total = items.len();
            Ok((
                encode(
                    Response::ok(
                        KIND_ARTIFACTS,
                        "artifacts listed",
                        json!({"job_id": job_id, "items": items, "total": total}),
                    ),
                    echo_request_id.as_deref(),
                )?,
                true,
            ))
        }
        _ => Err(usage()),
    }
}

fn usage() -> CliError {
    CliError::new(
        "usage",
        "usage: kiln --json projects list | preflight --project <id> | build start --project <id> | job status|logs|cancel --job <id> | artifacts list --job <id>",
    )
}

/// Encodes a response and copies the received `--request-id` onto its
/// envelope. Never emits success with missing data.
fn encode<T: serde::Serialize>(
    response: Response<T>,
    request_id: Option<&str>,
) -> CliResult<Value> {
    let mut value = serde_json::to_value(response)
        .map_err(|_| CliError::new("internal", "kiln could not encode its result"))?;
    stamp_request_id(&mut value, request_id);
    Ok(value)
}

/// Emits one protocol line and reports whether the whole line reached the writer.
fn emit(value: &Value) -> bool {
    let stdout = std::io::stdout();
    emit_to(&mut stdout.lock(), value)
}

fn emit_to(writer: &mut impl Write, value: &Value) -> bool {
    let line = serde_json::to_string(value).unwrap_or_else(|_| FALLBACK.to_owned());
    writeln!(writer, "{line}").is_ok()
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};

    use serde_json::json;

    use super::emit_to;

    /// A writer whose protocol consumer has gone away.
    struct BrokenPipe;

    impl Write for BrokenPipe {
        fn write(&mut self, _buffer: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
        }
    }

    #[test]
    fn emit_to_reports_a_failed_write() {
        assert!(!emit_to(&mut BrokenPipe, &json!({"ok": true})));
    }

    #[test]
    fn emit_to_writes_one_line_and_reports_success() {
        let mut output = Vec::new();
        let value = json!({"ok": true, "kind": "jobs"});
        assert!(emit_to(&mut output, &value));
        let text = String::from_utf8(output).unwrap();
        assert_eq!(text.lines().count(), 1, "{text:?}");
        assert!(text.ends_with('\n'), "{text:?}");
        let decoded: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(decoded, value);
    }
}
