//! `inspect`: the read-only composite the release scripts need before/after an upgrade or rollback.
//!
//! One JSON object with `current`/`previous`/`versions`, the service state, the local `/health`,
//! `/api/panel` and `/api/local/update` answers, an optional page check, the data-root counters
//! (including `core_bytes`), the data-root SDDL, desktop/browser processes, the Summrise/Lead task
//! rows and an optional Setup hash. It never writes anything and never fails because one part is
//! missing: an unreachable endpoint becomes `{error: ...}`, an absent task/file a false/null value.

// Windows-only helpers are dead code on non-Windows builds; the library still compiles and
// tests there, and the CLI reports `unsupported_platform`.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::CliResult;
use crate::glob::contains_ignore_case;

#[cfg(windows)]
const HTTP_CAP: usize = 1_048_576;

pub struct InspectCommand {
    pub install: PathBuf,
    pub port: u16,
    pub page: bool,
    pub setup: Option<PathBuf>,
    pub task_match: Option<String>,
    pub markers: Vec<String>,
}

/// Read a pointer file (`current.txt`/`previous.txt`): trimmed text, or `None` when absent/empty.
fn read_pointer(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// The names of the directories under `<install>/versions`, sorted.
#[cfg(windows)]
fn versions_of(install: &Path) -> Vec<String> {
    let mut versions: Vec<String> = std::fs::read_dir(install.join("versions"))
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    versions.sort();
    versions
}

/// The tasks `inspect` reports: a `--task-match` substring, or the Summrise/Lead families by
/// default (the old script's `'Summrise|Lead'` filter).
pub fn task_selected(name: &str, task_match: Option<&str>) -> bool {
    match task_match {
        Some(needle) => contains_ignore_case(name, needle),
        None => contains_ignore_case(name, "summrise") || contains_ignore_case(name, "lead"),
    }
}

/// Whether a process row is a desktop-shell process (`SummriseDesktop` / `SummriseDesktop.exe`).
pub fn is_desktop_process(name: &str) -> bool {
    name.eq_ignore_ascii_case("SummriseDesktop") || name.eq_ignore_ascii_case("SummriseDesktop.exe")
}

/// Whether a process row is a browser engine using the product profile: `chrome*` with
/// `chrome-profile` in the command line (the old `browser_profile` filter).
pub fn is_browser_process(name: &str, cmdline: &str) -> bool {
    name.to_ascii_lowercase().starts_with("chrome")
        && contains_ignore_case(cmdline, "chrome-profile")
}

/// `inspect --install DIR [--port N] [--page] [--setup PATH] [--task-match SUBSTR] [--marker ...]`.
pub fn inspect(command: &InspectCommand) -> CliResult<Value> {
    #[cfg(not(windows))]
    {
        let _ = command;
        Err(crate::error::CliError::unsupported("inspect"))
    }
    #[cfg(windows)]
    {
        windows_impl::inspect(command)
    }
}

#[cfg(windows)]
mod windows_impl {
    use super::*;

    use serde_json::{json, Map};

    use crate::acl;
    use crate::error::ok;
    use crate::fsops;
    use crate::http;
    use crate::page;
    use crate::proc;
    use crate::service;
    use crate::task;

    fn base_url(port: u16) -> String {
        format!("http://127.0.0.1:{port}")
    }

    fn body_preview(body: &[u8]) -> String {
        let text = String::from_utf8_lossy(body);
        let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if one_line.chars().count() > 200 {
            one_line.chars().take(200).collect::<String>() + "…"
        } else {
            one_line
        }
    }

    /// GET `url` and return its JSON object, or `{error: ...}` when unreachable/non-2xx/non-JSON.
    fn get_json_or_error(base: &str, path: &str, origin: Option<&str>, timeout_ms: u64) -> Value {
        let url = format!("{base}{path}");
        match http::fetch("GET", &url, origin, &[], None, timeout_ms, HTTP_CAP) {
            Ok(response) => {
                if !(200..300).contains(&response.status) {
                    return json!({
                        "error": format!("HTTP {}: {}", response.status, body_preview(&response.body)),
                    });
                }
                match serde_json::from_slice::<Value>(&response.body) {
                    Ok(value @ Value::Object(_)) => value,
                    Ok(_) => {
                        json!({ "error": "the endpoint answered with a non-object JSON value" })
                    }
                    Err(error) => json!({
                        "error": format!(
                            "the endpoint answered a non-JSON body ({error}): {}",
                            body_preview(&response.body)
                        ),
                    }),
                }
            }
            Err(error) => json!({ "error": error.message }),
        }
    }

    pub(super) fn inspect(command: &InspectCommand) -> CliResult<Value> {
        let install = &command.install;
        let install_text = install.to_string_lossy().into_owned();
        let data_root = install.join("data");
        let base = base_url(command.port);

        // Parse markers before doing any network work so a malformed --marker is a usage error.
        let parsed_markers = page::parse_markers(&command.markers)?;
        let page_requested = command.page || !parsed_markers.is_empty();

        let current = read_pointer(&install.join("current.txt"));
        let previous = read_pointer(&install.join("previous.txt"));
        let versions = versions_of(install);

        let service = match service::status(service::DEFAULT_SERVICE_NAME) {
            Ok(status) => json!({
                "exists": status["exists"],
                "state": status["state"],
            }),
            Err(error) => json!({
                "exists": false,
                "state": "unknown",
                "error": error.message,
            }),
        };

        // /health takes no Origin; the same-origin local routes get the loopback Origin header.
        let health = get_json_or_error(&base, "/health", None, 6_000);
        let panel = get_json_or_error(&base, "/api/panel", Some(&base), 15_000);
        let update = get_json_or_error(&base, "/api/local/update", Some(&base), 15_000);

        let page = if page_requested {
            let url = format!("{base}/");
            match http::fetch(
                "GET",
                &url,
                Some(&base),
                &[],
                None,
                20_000,
                http::PAGE_BODY_CAP,
            ) {
                Ok(response) => {
                    let (markers, missing) =
                        page::evaluate_markers(&parsed_markers, &response.body);
                    json!({
                        "status": response.status,
                        "bytes": response.body.len(),
                        "markers": markers,
                        "missing": missing,
                    })
                }
                Err(error) => json!({ "error": error.message }),
            }
        } else {
            Value::Null
        };

        let counts = fsops::data_counts(&data_root);
        let key_files = fsops::key_files(&data_root);
        let sddl = acl::read_sddl(&data_root).unwrap_or_else(|_| "err".to_owned());
        let data = json!({
            "path": data_root.to_string_lossy(),
            "files": counts.files,
            "bytes": counts.bytes,
            "core_files": counts.core_files,
            "core_bytes": counts.core_bytes,
            "workspace_files": counts.workspace_files,
            "key_files": key_files,
            "sddl": sddl,
        });

        let processes = proc::processes()?;
        let desktop: Vec<Value> = processes
            .iter()
            .filter(|process| is_desktop_process(&process.name))
            .map(|process| json!({ "pid": process.pid, "session": process.session }))
            .collect();
        let browser: Vec<Value> = processes
            .iter()
            .filter(|process| is_browser_process(&process.name, &process.cmdline))
            .map(|process| {
                json!({
                    "name": process.name,
                    "pid": process.pid,
                    "session": process.session,
                })
            })
            .collect();

        let all_tasks = task::list(None)?;
        let tasks: Vec<Value> = all_tasks
            .iter()
            .filter(|task| task_selected(&task.name, command.task_match.as_deref()))
            .map(|task| {
                let mut row = Map::new();
                row.insert("name".into(), json!(task.name));
                row.insert("state".into(), json!(task.state));
                if let Some(last_result) = task.last_result {
                    row.insert("last_result".into(), json!(last_result));
                }
                Value::Object(row)
            })
            .collect();

        let mut document = Map::new();
        document.insert("install_root".into(), json!(install_text));
        document.insert(
            "current".into(),
            current.map(Value::String).unwrap_or(Value::Null),
        );
        document.insert(
            "previous".into(),
            previous.map(Value::String).unwrap_or(Value::Null),
        );
        document.insert("versions".into(), json!(versions));
        document.insert("service".into(), service);
        document.insert("health".into(), health);
        document.insert("panel".into(), panel);
        if page_requested {
            document.insert("page".into(), page);
        }
        document.insert("update".into(), update);
        document.insert("data".into(), data);
        document.insert("desktop".into(), json!(desktop));
        document.insert("browser".into(), json!(browser));
        document.insert("tasks".into(), json!(tasks));
        if let Some(setup) = &command.setup {
            document.insert("setup".into(), fsops::setup_info(setup));
        }
        Ok(ok(Value::Object(document)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_selection_defaults_to_summrise_and_lead_families() {
        assert!(task_selected("SummriseRepair", None));
        assert!(task_selected("LeadCleanup216", None));
        assert!(task_selected("LeadingTask", None));
        assert!(!task_selected("MicrosoftUpdate", None));
        assert!(task_selected("LeadCleanup216", Some("cleanup")));
        assert!(!task_selected("SummriseRepair", Some("cleanup")));
    }

    #[test]
    fn process_classifiers_match_the_old_script_filters() {
        assert!(is_desktop_process("SummriseDesktop"));
        assert!(is_desktop_process("summrisedesktop.exe"));
        assert!(!is_desktop_process("SummriseDesktopUpdater.exe"));

        assert!(is_browser_process(
            "chrome-headless-shell.exe",
            "--user-data-dir=C:\\Data\\chrome-profile\\default"
        ));
        assert!(is_browser_process("chrome.exe", "--x Chrome-Profile --y"));
        assert!(!is_browser_process("chrome.exe", "--headless"));
        assert!(!is_browser_process("msedge.exe", "chrome-profile"));
    }

    #[test]
    fn read_pointer_trims_and_treats_empty_as_absent() {
        let dir = std::env::temp_dir().join(format!(
            "summrise-ops-inspect-{}-{}",
            std::process::id(),
            crate::timeutil::now_unix_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pointer = dir.join("current.txt");
        assert_eq!(read_pointer(&pointer), None);
        std::fs::write(&pointer, " 2.2.16 \n").unwrap();
        assert_eq!(read_pointer(&pointer), Some("2.2.16".to_owned()));
        std::fs::write(&pointer, "  \n").unwrap();
        assert_eq!(read_pointer(&pointer), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_inspect_is_unsupported() {
        let command = InspectCommand {
            install: PathBuf::from("/opt/summrise"),
            port: 18080,
            page: false,
            setup: None,
            task_match: None,
            markers: vec![],
        };
        assert_eq!(inspect(&command).unwrap_err().code, "unsupported_platform");
    }
}
