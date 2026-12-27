//! Task Scheduler through COM (`ITaskService`), not `schtasks`.
//!
//! One module owns query, list, register, start, unregister and wait for the whole product: the
//! installer, the device start hook, the launcher and the repair runner all go through it. Actions
//! are registered with `IExecAction::SetPath` and `SetArguments` as separate fields (the old
//! `schtasks` quoting failure is structurally gone) and nothing is ever started through a shell.
//!
//! Absence is a value, not an error: `query` returns `Ok(None)` when Task Scheduler says the task
//! does not exist (HRESULT `0x80070002`), so `task status` prints `exists:false` and exits 0.
//! Task state strings are PowerShell's (`Ready`, `Running`, `Disabled`, `Queued`, `Unknown`) so the
//! existing scripts' `state == 'Ready'` comparisons keep working; timestamps are Unix milliseconds.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{ok, CliError, CliResult};

/// The one reference to a task's executable and argument string, as Task Scheduler stores them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskAction {
    pub path: String,
    pub arguments: String,
}

impl TaskAction {
    pub fn as_json(&self) -> Value {
        serde_json::json!({ "path": self.path, "arguments": self.arguments })
    }
}

/// `--trigger`: a one-shot time trigger starting now, a boot trigger, or a repeating time trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskTrigger {
    Once,
    OnStart,
    Minute(u32),
}

impl TaskTrigger {
    /// Parse `once`, `onstart` or `minute:N` (N >= 1).
    pub fn parse(text: &str) -> Result<TaskTrigger, String> {
        match text {
            "once" => Ok(TaskTrigger::Once),
            "onstart" => Ok(TaskTrigger::OnStart),
            other => {
                if let Some(rest) = other.strip_prefix("minute:") {
                    let minutes: u32 = rest.parse().map_err(|_| {
                        format!("--trigger minute:N needs a positive integer, got {other:?}")
                    })?;
                    if minutes == 0 {
                        return Err("--trigger minute:N needs N >= 1".to_owned());
                    }
                    Ok(TaskTrigger::Minute(minutes))
                } else {
                    Err(format!(
                        "--trigger must be once, onstart or minute:N, got {other:?}"
                    ))
                }
            }
        }
    }
}

/// Who the task runs as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Principal {
    /// `TASK_LOGON_SERVICE_ACCOUNT` with user `SYSTEM`.
    System,
    /// `TASK_LOGON_INTERACTIVE_TOKEN` with the named user (`DOMAIN\user`).
    Interactive(String),
}

/// Clap value for `--principal` (the command-line spelling of [`Principal`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum TaskPrincipalArg {
    System,
    Interactive,
}

/// Clap value for `--run-level` (the command-line spelling of [`RunLevel`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum TaskRunLevelArg {
    Highest,
    Limited,
}

/// `--run-level highest|limited`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunLevel {
    Highest,
    Limited,
}

/// One `task register` request.
#[derive(Clone, Debug)]
pub struct TaskRegistration {
    pub name: String,
    pub action: TaskAction,
    pub principal: Principal,
    pub run_level: RunLevel,
    pub trigger: TaskTrigger,
    pub time_limit_minutes: Option<u32>,
    pub replace: bool,
}

/// A registered task's full state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskInfo {
    pub name: String,
    pub path: String,
    pub enabled: bool,
    pub state: String,
    pub last_run_ms: Option<u64>,
    pub last_result: Option<u32>,
    pub next_run_ms: Option<u64>,
    pub action: Option<TaskAction>,
}

/// One `task list` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSummary {
    pub name: String,
    pub path: String,
    pub state: String,
    pub enabled: bool,
    pub last_result: Option<u32>,
}

/// The result of `task wait`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskWaitOutcome {
    pub state: String,
    pub gone: bool,
    pub attempts: u32,
}

/// The PowerShell-compatible state name for a `TASK_STATE` numeric value (pure and testable).
pub fn state_name_from_raw(raw: i32) -> &'static str {
    match raw {
        0 => "Unknown",
        1 => "Disabled",
        2 => "Queued",
        3 => "Ready",
        4 => "Running",
        _ => "Unknown",
    }
}

/// Query one task; `Ok(None)` is "absent", never an error.
pub fn query(name: &str) -> CliResult<Option<TaskInfo>> {
    #[cfg(windows)]
    {
        windows_impl::query(name)
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        Err(CliError::unsupported("task status"))
    }
}

/// List the root folder's tasks, optionally filtered by a case-insensitive name substring.
pub fn list(match_substr: Option<&str>) -> CliResult<Vec<TaskSummary>> {
    #[cfg(windows)]
    {
        windows_impl::list(match_substr)
    }
    #[cfg(not(windows))]
    {
        let _ = match_substr;
        Err(CliError::unsupported("task list"))
    }
}

/// Register (or with `replace`, replace) a task. A non-replace registration of an existing name is
/// refused with `task_exists`.
pub fn register(spec: &TaskRegistration) -> CliResult<()> {
    #[cfg(windows)]
    {
        windows_impl::register(spec)
    }
    #[cfg(not(windows))]
    {
        let _ = spec;
        Err(CliError::unsupported("task register"))
    }
}

/// Start a registered task immediately (`IRegisteredTask::Run`).
pub fn start(name: &str) -> CliResult<()> {
    #[cfg(windows)]
    {
        windows_impl::start(name)
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        Err(CliError::unsupported("task start"))
    }
}

/// Unregister a task; returns `true` when removed, `false` when absent and `if_present`.
pub fn unregister(name: &str, if_present: bool) -> CliResult<bool> {
    #[cfg(windows)]
    {
        windows_impl::unregister(name, if_present)
    }
    #[cfg(not(windows))]
    {
        let _ = (name, if_present);
        Err(CliError::unsupported("task unregister"))
    }
}

/// Wait until the task is not Running (default) or no longer exists (`gone`).
pub fn wait(name: &str, gone: bool, timeout_ms: u64) -> CliResult<TaskWaitOutcome> {
    #[cfg(windows)]
    {
        windows_impl::wait(name, gone, timeout_ms)
    }
    #[cfg(not(windows))]
    {
        let _ = (name, gone, timeout_ms);
        Err(CliError::unsupported("task wait"))
    }
}

/// The CLI document for `task status`.
pub fn status_document(name: &str, info: Option<&TaskInfo>) -> Value {
    let Some(info) = info else {
        return ok(serde_json::json!({
            "name": name,
            "exists": false,
            "enabled": false,
            "state": "",
        }));
    };
    let mut document = serde_json::Map::new();
    document.insert("name".into(), serde_json::json!(info.name));
    document.insert("exists".into(), serde_json::json!(true));
    document.insert("enabled".into(), serde_json::json!(info.enabled));
    document.insert("state".into(), serde_json::json!(info.state));
    if let Some(last_run_ms) = info.last_run_ms {
        document.insert("last_run_ms".into(), serde_json::json!(last_run_ms));
    }
    if let Some(last_result) = info.last_result {
        document.insert("last_result".into(), serde_json::json!(last_result));
    }
    if let Some(next_run_ms) = info.next_run_ms {
        document.insert("next_run_ms".into(), serde_json::json!(next_run_ms));
    }
    if let Some(action) = &info.action {
        document.insert("action".into(), action.as_json());
    }
    ok(Value::Object(document))
}

/// The CLI document for `task action`.
pub fn action_document(name: &str, info: &TaskInfo) -> Value {
    let _ = name;
    let action = info
        .action
        .as_ref()
        .map(TaskAction::as_json)
        .unwrap_or(Value::Null);
    ok(serde_json::json!({
        "name": info.name,
        "exists": true,
        "action": action,
        "enabled": info.enabled,
    }))
}

/// The CLI document for `task list`.
pub fn list_document(tasks: &[TaskSummary]) -> Value {
    let rows: Vec<Value> = tasks
        .iter()
        .map(|task| {
            let mut row = serde_json::Map::new();
            row.insert("name".into(), serde_json::json!(task.name));
            row.insert("path".into(), serde_json::json!(task.path));
            row.insert("state".into(), serde_json::json!(task.state));
            row.insert("enabled".into(), serde_json::json!(task.enabled));
            if let Some(last_result) = task.last_result {
                row.insert("last_result".into(), serde_json::json!(last_result));
            }
            Value::Object(row)
        })
        .collect();
    ok(serde_json::json!({ "tasks": rows }))
}

/// The CLI document for `task wait`.
pub fn wait_document(name: &str, outcome: &TaskWaitOutcome, gone: bool) -> Value {
    if gone {
        ok(serde_json::json!({
            "name": name,
            "gone": true,
            "attempts": outcome.attempts,
        }))
    } else {
        ok(serde_json::json!({
            "name": name,
            "state": outcome.state,
            "attempts": outcome.attempts,
        }))
    }
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use std::time::{Duration, Instant};

    use windows::core::{Interface, BSTR};
    use windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::System::TaskScheduler::{
        IExecAction, IRegisteredTask, ITaskDefinition, ITaskFolder, ITaskService, TaskScheduler,
        TASK_ACTION_EXEC, TASK_CREATE, TASK_CREATE_OR_UPDATE, TASK_ENUM_HIDDEN,
        TASK_INSTANCES_IGNORE_NEW, TASK_LOGON_INTERACTIVE_TOKEN, TASK_LOGON_SERVICE_ACCOUNT,
        TASK_LOGON_TYPE, TASK_RUNLEVEL_HIGHEST, TASK_RUNLEVEL_LUA, TASK_RUNLEVEL_TYPE,
        TASK_TRIGGER_BOOT, TASK_TRIGGER_TIME,
    };
    use windows::Win32::System::Variant::{VariantClear, VARIANT, VT_BSTR, VT_I4};

    use crate::timeutil::{local_start_boundary_now, ole_local_to_unix_ms};

    const POLL_INTERVAL_MS: u64 = 200;
    /// HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND) / ERROR_PATH_NOT_FOUND: Task Scheduler's answer for
    /// an unknown task. This is absence, not a COM failure.
    const HR_FILE_NOT_FOUND: u32 = 0x8007_0002;
    const HR_PATH_NOT_FOUND: u32 = 0x8007_0003;
    /// HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS): non-replace registration of an existing task.
    const HR_ALREADY_EXISTS: u32 = 0x8007_00B7;
    /// HRESULT_FROM_WIN32(ERROR_ACCESS_DENIED).
    const HR_ACCESS_DENIED: u32 = 0x8007_0005;
    /// RPC_E_CHANGED_MODE: the thread already has COM in another apartment model.
    const HR_CHANGED_MODE: u32 = 0x8001_0106;

    fn hr(error: &windows::core::Error) -> u32 {
        error.code().0 as u32
    }

    fn is_task_not_found(error: &windows::core::Error) -> bool {
        matches!(hr(error), HR_FILE_NOT_FOUND | HR_PATH_NOT_FOUND)
    }

    fn is_access_denied(error: &windows::core::Error) -> bool {
        hr(error) == HR_ACCESS_DENIED
    }

    fn com_error(context: &str, error: windows::core::Error) -> CliError {
        if is_access_denied(&error) {
            CliError::refused(
                "access_denied",
                format!("access denied during {context}: {error}; elevation is required"),
            )
        } else if is_task_not_found(&error) {
            CliError::refused("not_found", format!("{context}: {error}"))
        } else {
            CliError::failure("task_service_error", format!("{context}: {error}"))
        }
    }

    /// `CoInitializeEx`/`CoUninitialize` for the duration of one call. A thread that already has COM
    /// in another model keeps working and is not uninitialized.
    struct ComGuard {
        uninit: bool,
    }

    impl ComGuard {
        fn init() -> CliResult<Self> {
            let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if result.is_ok() {
                Ok(ComGuard { uninit: true })
            } else if result.0 as u32 == HR_CHANGED_MODE {
                Ok(ComGuard { uninit: false })
            } else {
                Err(CliError::failure(
                    "com_init_failed",
                    format!("CoInitializeEx failed: {}", result.message()),
                ))
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct TaskSession {
        service: ITaskService,
        folder: ITaskFolder,
        // Declared last so the COM apartment outlives the interfaces above it.
        _guard: ComGuard,
    }

    fn open_session() -> CliResult<TaskSession> {
        let guard = ComGuard::init()?;
        let service: ITaskService =
            unsafe { CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER) }
                .map_err(|error| com_error("CoCreateInstance(TaskScheduler)", error))?;
        let empty = VARIANT::default();
        unsafe { service.Connect(&empty, &empty, &empty, &empty) }
            .map_err(|error| com_error("ITaskService::Connect", error))?;
        let folder = unsafe { service.GetFolder(&BSTR::from("\\")) }
            .map_err(|error| com_error("ITaskService::GetFolder", error))?;
        Ok(TaskSession {
            service,
            folder,
            _guard: guard,
        })
    }

    fn variant_bstr(value: &str) -> VARIANT {
        let mut variant = VARIANT::default();
        unsafe {
            let inner = &mut *variant.Anonymous.Anonymous;
            inner.vt = VT_BSTR;
            inner.Anonymous.bstrVal = core::mem::ManuallyDrop::new(BSTR::from(value));
        }
        variant
    }

    fn variant_i4(value: i32) -> VARIANT {
        let mut variant = VARIANT::default();
        unsafe {
            let inner = &mut *variant.Anonymous.Anonymous;
            inner.vt = VT_I4;
            inner.Anonymous.lVal = value;
        }
        variant
    }

    fn clear_variant(variant: &mut VARIANT) {
        unsafe {
            let _ = VariantClear(variant);
        }
    }

    fn get_task(folder: &ITaskFolder, name: &str) -> CliResult<Option<IRegisteredTask>> {
        match unsafe { folder.GetTask(&BSTR::from(name)) } {
            Ok(task) => Ok(Some(task)),
            Err(error) if is_task_not_found(&error) => Ok(None),
            Err(error) => Err(com_error("ITaskFolder::GetTask", error)),
        }
    }

    fn read_action(task: &IRegisteredTask) -> CliResult<Option<TaskAction>> {
        let definition: ITaskDefinition = unsafe { task.Definition() }
            .map_err(|error| com_error("IRegisteredTask::Definition", error))?;
        let actions = unsafe { definition.Actions() }
            .map_err(|error| com_error("ITaskDefinition::Actions", error))?;
        let mut count: i32 = 0;
        unsafe { actions.Count(&mut count) }
            .map_err(|error| com_error("IActionCollection::Count", error))?;
        if count < 1 {
            return Ok(None);
        }
        let action = unsafe { actions.get_Item(1) }
            .map_err(|error| com_error("IActionCollection::get_Item", error))?;
        let exec: IExecAction = action
            .cast()
            .map_err(|error| com_error("IAction as IExecAction", error))?;
        let mut path = BSTR::new();
        let mut arguments = BSTR::new();
        unsafe {
            exec.Path(&mut path)
                .map_err(|error| com_error("IExecAction::Path", error))?;
            exec.Arguments(&mut arguments)
                .map_err(|error| com_error("IExecAction::Arguments", error))?;
        }
        Ok(Some(TaskAction {
            path: path.to_string(),
            arguments: arguments.to_string(),
        }))
    }

    fn info_from_task(task: &IRegisteredTask) -> CliResult<TaskInfo> {
        let name = unsafe { task.Name() }
            .map_err(|error| com_error("IRegisteredTask::Name", error))?
            .to_string();
        let path = unsafe { task.Path() }
            .map_err(|error| com_error("IRegisteredTask::Path", error))?
            .to_string();
        let state =
            unsafe { task.State() }.map_err(|error| com_error("IRegisteredTask::State", error))?;
        let enabled = unsafe { task.Enabled() }
            .map_err(|error| com_error("IRegisteredTask::Enabled", error))?
            .0
            != 0;
        let last_result = unsafe { task.LastTaskResult() }
            .ok()
            .map(|result| result as u32);
        let last_run_ms = unsafe { task.LastRunTime() }
            .ok()
            .and_then(ole_local_to_unix_ms)
            .map(|ms| ms as u64);
        let next_run_ms = unsafe { task.NextRunTime() }
            .ok()
            .and_then(ole_local_to_unix_ms)
            .map(|ms| ms as u64);
        let action = read_action(task).ok().flatten();
        Ok(TaskInfo {
            name,
            path,
            enabled,
            state: state_name_from_raw(state.0).to_owned(),
            last_run_ms,
            last_result,
            next_run_ms,
            action,
        })
    }

    pub(super) fn query(name: &str) -> CliResult<Option<TaskInfo>> {
        let session = open_session()?;
        let Some(task) = get_task(&session.folder, name)? else {
            return Ok(None);
        };
        info_from_task(&task).map(Some)
    }

    pub(super) fn list(match_substr: Option<&str>) -> CliResult<Vec<TaskSummary>> {
        let session = open_session()?;
        let tasks = unsafe { session.folder.GetTasks(TASK_ENUM_HIDDEN.0) }
            .map_err(|error| com_error("ITaskFolder::GetTasks", error))?;
        let count = unsafe { tasks.Count() }
            .map_err(|error| com_error("IRegisteredTaskCollection::Count", error))?;
        let mut rows = Vec::new();
        for index in 1..=count {
            let index_variant = variant_i4(index);
            let task = unsafe { tasks.get_Item(&index_variant) }
                .map_err(|error| com_error("IRegisteredTaskCollection::get_Item", error))?;
            let name = unsafe { task.Name() }
                .map_err(|error| com_error("IRegisteredTask::Name", error))?
                .to_string();
            if let Some(needle) = match_substr {
                if !crate::glob::contains_ignore_case(&name, needle) {
                    continue;
                }
            }
            let path = unsafe { task.Path() }
                .map_err(|error| com_error("IRegisteredTask::Path", error))?
                .to_string();
            let state = unsafe { task.State() }
                .map_err(|error| com_error("IRegisteredTask::State", error))?;
            let enabled = unsafe { task.Enabled() }
                .map_err(|error| com_error("IRegisteredTask::Enabled", error))?
                .0
                != 0;
            let last_result = unsafe { task.LastTaskResult() }
                .ok()
                .map(|result| result as u32);
            rows.push(TaskSummary {
                name,
                path,
                state: state_name_from_raw(state.0).to_owned(),
                enabled,
                last_result,
            });
        }
        rows.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(rows)
    }

    fn run_level_type(level: RunLevel) -> TASK_RUNLEVEL_TYPE {
        match level {
            RunLevel::Highest => TASK_RUNLEVEL_HIGHEST,
            RunLevel::Limited => TASK_RUNLEVEL_LUA,
        }
    }

    pub(super) fn register(spec: &TaskRegistration) -> CliResult<()> {
        let session = open_session()?;
        let definition: ITaskDefinition = unsafe { session.service.NewTask(0) }
            .map_err(|error| com_error("ITaskService::NewTask", error))?;

        // Registration information: a stable description/author for the operator's Task Scheduler
        // UI. Failure here is not fatal to registration.
        if let Ok(registration) = unsafe { definition.RegistrationInfo() } {
            let _ = unsafe { registration.SetAuthor(&BSTR::from("Summrise")) };
            let _ = unsafe {
                registration.SetDescription(&BSTR::from(
                    "Summrise scheduled task managed by summrise-ops",
                ))
            };
        }

        let (user_id, logon_type): (String, TASK_LOGON_TYPE) = match &spec.principal {
            Principal::System => ("SYSTEM".to_owned(), TASK_LOGON_SERVICE_ACCOUNT),
            Principal::Interactive(user) => (user.clone(), TASK_LOGON_INTERACTIVE_TOKEN),
        };
        if user_id.trim().is_empty() {
            return Err(CliError::usage(
                "missing_user",
                "--principal interactive needs --user DOMAIN\\user",
            ));
        }
        let principal = unsafe { definition.Principal() }
            .map_err(|error| com_error("ITaskDefinition::Principal", error))?;
        unsafe {
            principal
                .SetUserId(&BSTR::from(user_id.as_str()))
                .map_err(|error| com_error("IPrincipal::SetUserId", error))?;
            principal
                .SetLogonType(logon_type)
                .map_err(|error| com_error("IPrincipal::SetLogonType", error))?;
            principal
                .SetRunLevel(run_level_type(spec.run_level))
                .map_err(|error| com_error("IPrincipal::SetRunLevel", error))?;
        }

        let settings = unsafe { definition.Settings() }
            .map_err(|error| com_error("ITaskDefinition::Settings", error))?;
        unsafe {
            settings
                .SetEnabled(VARIANT_TRUE)
                .map_err(|error| com_error("ITaskSettings::SetEnabled", error))?;
            settings
                .SetDisallowStartIfOnBatteries(VARIANT_FALSE)
                .map_err(|error| {
                    com_error("ITaskSettings::SetDisallowStartIfOnBatteries", error)
                })?;
            settings
                .SetStopIfGoingOnBatteries(VARIANT_FALSE)
                .map_err(|error| com_error("ITaskSettings::SetStopIfGoingOnBatteries", error))?;
            settings
                .SetStartWhenAvailable(VARIANT_TRUE)
                .map_err(|error| com_error("ITaskSettings::SetStartWhenAvailable", error))?;
            settings
                .SetMultipleInstances(TASK_INSTANCES_IGNORE_NEW)
                .map_err(|error| com_error("ITaskSettings::SetMultipleInstances", error))?;
            settings
                .SetAllowHardTerminate(VARIANT_TRUE)
                .map_err(|error| com_error("ITaskSettings::SetAllowHardTerminate", error))?;
        }
        if let Some(minutes) = spec.time_limit_minutes {
            if minutes == 0 {
                return Err(CliError::usage(
                    "invalid_time_limit",
                    "--time-limit-minutes must be at least 1",
                ));
            }
            unsafe {
                settings
                    .SetExecutionTimeLimit(&BSTR::from(format!("PT{minutes}M")))
                    .map_err(|error| com_error("ITaskSettings::SetExecutionTimeLimit", error))?;
            }
        }

        let triggers = unsafe { definition.Triggers() }
            .map_err(|error| com_error("ITaskDefinition::Triggers", error))?;
        match spec.trigger {
            TaskTrigger::Once => {
                let trigger = unsafe { triggers.Create(TASK_TRIGGER_TIME) }
                    .map_err(|error| com_error("ITriggerCollection::Create(time)", error))?;
                unsafe {
                    trigger
                        .SetStartBoundary(&BSTR::from(local_start_boundary_now()))
                        .map_err(|error| com_error("ITrigger::SetStartBoundary", error))?;
                    trigger
                        .SetEnabled(VARIANT_TRUE)
                        .map_err(|error| com_error("ITrigger::SetEnabled", error))?;
                }
            }
            TaskTrigger::OnStart => {
                let trigger = unsafe { triggers.Create(TASK_TRIGGER_BOOT) }
                    .map_err(|error| com_error("ITriggerCollection::Create(boot)", error))?;
                unsafe {
                    trigger
                        .SetEnabled(VARIANT_TRUE)
                        .map_err(|error| com_error("ITrigger::SetEnabled", error))?;
                }
            }
            TaskTrigger::Minute(minutes) => {
                if minutes == 0 {
                    return Err(CliError::usage(
                        "invalid_trigger",
                        "--trigger minute:N needs N >= 1",
                    ));
                }
                let trigger = unsafe { triggers.Create(TASK_TRIGGER_TIME) }
                    .map_err(|error| com_error("ITriggerCollection::Create(time)", error))?;
                unsafe {
                    trigger
                        .SetStartBoundary(&BSTR::from(local_start_boundary_now()))
                        .map_err(|error| com_error("ITrigger::SetStartBoundary", error))?;
                    trigger
                        .SetEnabled(VARIANT_TRUE)
                        .map_err(|error| com_error("ITrigger::SetEnabled", error))?;
                }
                let repetition = unsafe { trigger.Repetition() }
                    .map_err(|error| com_error("ITrigger::Repetition", error))?;
                unsafe {
                    repetition
                        .SetInterval(&BSTR::from(format!("PT{minutes}M")))
                        .map_err(|error| com_error("IRepetitionPattern::SetInterval", error))?;
                    // No Duration: repeat indefinitely.
                    let _ = repetition.SetDuration(&BSTR::from(""));
                    repetition
                        .SetStopAtDurationEnd(VARIANT_FALSE)
                        .map_err(|error| {
                            com_error("IRepetitionPattern::SetStopAtDurationEnd", error)
                        })?;
                }
            }
        }

        let actions = unsafe { definition.Actions() }
            .map_err(|error| com_error("ITaskDefinition::Actions", error))?;
        let action = unsafe { actions.Create(TASK_ACTION_EXEC) }
            .map_err(|error| com_error("IActionCollection::Create", error))?;
        let exec: IExecAction = action
            .cast()
            .map_err(|error| com_error("IAction as IExecAction", error))?;
        unsafe {
            exec.SetPath(&BSTR::from(spec.action.path.as_str()))
                .map_err(|error| com_error("IExecAction::SetPath", error))?;
            exec.SetArguments(&BSTR::from(spec.action.arguments.as_str()))
                .map_err(|error| com_error("IExecAction::SetArguments", error))?;
        }

        let flags = if spec.replace {
            TASK_CREATE_OR_UPDATE.0
        } else {
            TASK_CREATE.0
        };
        let mut user_variant = variant_bstr(&user_id);
        let empty = VARIANT::default();
        let result = unsafe {
            session.folder.RegisterTaskDefinition(
                &BSTR::from(spec.name.as_str()),
                &definition,
                flags,
                &user_variant,
                &empty,
                logon_type,
                &empty,
            )
        };
        clear_variant(&mut user_variant);
        match result {
            Ok(_) => Ok(()),
            Err(error) => {
                if !spec.replace && hr(&error) == HR_ALREADY_EXISTS {
                    Err(CliError::refused(
                        "task_exists",
                        format!(
                            "task {} already exists; pass --replace to replace it",
                            spec.name
                        ),
                    ))
                } else {
                    Err(com_error("ITaskFolder::RegisterTaskDefinition", error))
                }
            }
        }
    }

    pub(super) fn start(name: &str) -> CliResult<()> {
        let session = open_session()?;
        let Some(task) = get_task(&session.folder, name)? else {
            return Err(CliError::refused(
                "not_found",
                format!("task {name} is not registered"),
            ));
        };
        let empty = VARIANT::default();
        unsafe { task.Run(&empty) }.map_err(|error| com_error("IRegisteredTask::Run", error))?;
        Ok(())
    }

    pub(super) fn unregister(name: &str, if_present: bool) -> CliResult<bool> {
        let session = open_session()?;
        if get_task(&session.folder, name)?.is_none() {
            if if_present {
                return Ok(false);
            }
            return Err(CliError::refused(
                "not_found",
                format!("task {name} is not registered"),
            ));
        }
        unsafe { session.folder.DeleteTask(&BSTR::from(name), 0) }
            .map_err(|error| com_error("ITaskFolder::DeleteTask", error))?;
        Ok(true)
    }

    pub(super) fn wait(name: &str, gone: bool, timeout_ms: u64) -> CliResult<TaskWaitOutcome> {
        let session = open_session()?;
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut attempts: u32 = 0;
        let mut last_state: String;
        loop {
            attempts = attempts.saturating_add(1);
            match get_task(&session.folder, name)? {
                Some(task) => {
                    let state = unsafe { task.State() }
                        .map_err(|error| com_error("IRegisteredTask::State", error))?;
                    last_state = state_name_from_raw(state.0).to_owned();
                    if gone {
                        // still present: keep polling
                    } else if last_state != "Running" {
                        return Ok(TaskWaitOutcome {
                            state: last_state,
                            gone: false,
                            attempts,
                        });
                    }
                }
                None => {
                    // Absent: not Running (default) and already gone (`gone`).
                    return Ok(TaskWaitOutcome {
                        state: "Unknown".to_owned(),
                        gone: true,
                        attempts,
                    });
                }
            }
            if Instant::now() >= deadline {
                let message = if gone {
                    format!("task {name} still exists after {timeout_ms} ms (state {last_state})")
                } else {
                    format!("task {name} is still Running after {timeout_ms} ms")
                };
                return Err(
                    CliError::failure("timeout", message).with_extra(serde_json::json!({
                        "name": name,
                        "state": last_state,
                        "attempts": attempts,
                    })),
                );
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let wait = remaining.min(Duration::from_millis(POLL_INTERVAL_MS));
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_state_names_match_powershell() {
        assert_eq!(state_name_from_raw(0), "Unknown");
        assert_eq!(state_name_from_raw(1), "Disabled");
        assert_eq!(state_name_from_raw(2), "Queued");
        assert_eq!(state_name_from_raw(3), "Ready");
        assert_eq!(state_name_from_raw(4), "Running");
        assert_eq!(state_name_from_raw(-1), "Unknown");
    }

    #[test]
    fn trigger_parser() {
        assert_eq!(TaskTrigger::parse("once"), Ok(TaskTrigger::Once));
        assert_eq!(TaskTrigger::parse("onstart"), Ok(TaskTrigger::OnStart));
        assert_eq!(TaskTrigger::parse("minute:5"), Ok(TaskTrigger::Minute(5)));
        assert!(TaskTrigger::parse("minute:0").is_err());
        assert!(TaskTrigger::parse("minute:x").is_err());
        assert!(TaskTrigger::parse("daily").is_err());
        assert!(TaskTrigger::parse("").is_err());
    }

    #[test]
    fn absent_status_has_exists_false_and_exit_zero_shape() {
        let document = status_document("SummriseRepair", None);
        assert_eq!(document["ok"], serde_json::json!(true));
        assert_eq!(document["exists"], serde_json::json!(false));
        assert_eq!(document["name"], serde_json::json!("SummriseRepair"));
        assert!(document.get("last_run_ms").is_none());
    }

    #[test]
    fn present_status_omits_unset_moments() {
        let info = TaskInfo {
            name: "SummriseRepair".into(),
            path: "\\SummriseRepair".into(),
            enabled: true,
            state: "Ready".into(),
            last_run_ms: None,
            last_result: Some(26_7011),
            next_run_ms: None,
            action: Some(TaskAction {
                path: "C:\\Summrise\\summrise-ops.exe".into(),
                arguments: "repair".into(),
            }),
        };
        let document = status_document("SummriseRepair", Some(&info));
        assert_eq!(document["ok"], serde_json::json!(true));
        assert_eq!(document["exists"], serde_json::json!(true));
        assert_eq!(document["state"], serde_json::json!("Ready"));
        assert_eq!(document["last_result"], serde_json::json!(26_7011));
        assert!(document.get("last_run_ms").is_none());
        assert!(document.get("next_run_ms").is_none());
        assert_eq!(
            document["action"]["path"],
            serde_json::json!("C:\\Summrise\\summrise-ops.exe")
        );
    }

    #[test]
    fn list_and_wait_shapes() {
        let document = list_document(&[TaskSummary {
            name: "SummriseRepair".into(),
            path: "\\SummriseRepair".into(),
            state: "Ready".into(),
            enabled: true,
            last_result: Some(0),
        }]);
        assert_eq!(
            document["tasks"][0]["name"],
            serde_json::json!("SummriseRepair")
        );
        assert_eq!(document["tasks"][0]["last_result"], serde_json::json!(0));

        let gone = wait_document(
            "Relay",
            &TaskWaitOutcome {
                state: "Unknown".into(),
                gone: true,
                attempts: 2,
            },
            true,
        );
        assert_eq!(gone["gone"], serde_json::json!(true));
        assert_eq!(gone["attempts"], serde_json::json!(2));

        let idle = wait_document(
            "SummriseRepair",
            &TaskWaitOutcome {
                state: "Ready".into(),
                gone: false,
                attempts: 1,
            },
            false,
        );
        assert_eq!(idle["state"], serde_json::json!("Ready"));
    }
}
