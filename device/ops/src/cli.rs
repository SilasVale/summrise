//! The `summrise-ops` command line: clap definitions, dispatch, JSON printing and exit codes.
//!
//! Subcommands, flags and exit codes follow the v2.2.16 ops implementation contract exactly. Every
//! ordinary subcommand writes one JSON object to stdout; `--help`/`--version` are clap's; clap
//! usage errors go to stderr with exit 2; semantic usage/refusal/OS errors are JSON on stdout with
//! exit 2/3/4.

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};

use crate::error::{ok, CliError, CliResult, EXIT_OK};
use crate::task::{TaskAction, TaskPrincipalArg, TaskRegistration, TaskRunLevelArg, TaskTrigger};
use crate::{
    acl, cert, fsops, http, inspect, operator, page, probe, proc as procmod, release_cleanup,
    repair, service, task, trust, update,
};

/// The result of one dispatched command.
pub enum Outcome {
    /// Print this JSON document and exit 0.
    Json(Value),
    /// Print this document and exit with the given code (commands that write a result file and own
    /// their success/failure document, such as `update rollback` and `operator`).
    JsonExit(Value, i32),
    /// Already wrote plain command output; exit with this code (`probe echo|sleep|encoding`).
    Plain(i32),
}

/// Run the CLI and return the process exit code.
pub fn run<I, T>(args: I) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => {
            let code = error.exit_code();
            let _ = error.print();
            return code;
        }
    };
    match dispatch(cli.command) {
        Ok(Outcome::Json(document)) => {
            print_json(&document);
            EXIT_OK
        }
        Ok(Outcome::JsonExit(document, exit)) => {
            print_json(&document);
            exit
        }
        Ok(Outcome::Plain(exit)) => exit,
        Err(error) => {
            print_json(&error.document());
            error.exit
        }
    }
}

/// Print one compact JSON document (no spaces) and a newline.
pub fn print_json(document: &Value) {
    let text = serde_json::to_string(document).unwrap_or_else(|_| {
        "{\"error\":{\"code\":\"serialize_failed\",\"message\":\"cannot serialize the result\"},\"ok\":false}"
            .to_owned()
    });
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    let _ = writeln!(lock, "{text}");
    let _ = lock.flush();
}

fn parse_port(text: &str) -> Result<u16, String> {
    let port: u16 = text
        .parse()
        .map_err(|_| format!("port must be an integer in 1..65535, got {text:?}"))?;
    if port == 0 {
        return Err("port must be in 1..65535, got 0".to_owned());
    }
    Ok(port)
}

#[derive(Parser, Debug)]
#[command(
    name = "summrise-ops",
    version,
    about = "Native Windows operations for Summrise: task, service, trust, ACL, process, HTTP, file and probe primitives.",
    disable_help_subcommand = true,
    subcommand_required = true,
    arg_required_else_help = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Print the binary name, version and OS.
    Version,
    /// Windows service control through the SCM API.
    Service {
        #[command(subcommand)]
        command: ServiceCommand,
    },
    /// Windows Task Scheduler through COM.
    Task {
        #[command(subcommand)]
        command: TaskCommand,
    },
    /// The SummriseRepair task (native action, ensure decision, runner).
    Repair {
        #[command(subcommand)]
        command: RepairCommand,
    },
    /// Install the internal root certificate into the machine stores.
    Cert {
        #[command(subcommand)]
        command: CertCommand,
    },
    /// Authenticode verification through WinVerifyTrust.
    Trust {
        #[command(subcommand)]
        command: TrustCommand,
    },
    /// Read or apply the product's packed DACL profiles.
    Acl {
        #[command(subcommand)]
        command: AclCommand,
    },
    /// Process enumeration, termination and wait-gone with install-path identity checks.
    Proc {
        #[command(subcommand)]
        command: ProcCommand,
    },
    /// Session facts (the interactive user's explorer session).
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
    /// Local HTTP through WinHTTP.
    Http {
        #[command(subcommand)]
        command: HttpCli,
    },
    /// Download a file through WinHTTP and verify its SHA-256.
    Download(DownloadArgs),
    /// Read, hash, tail, stat or remove files.
    File {
        #[command(subcommand)]
        command: FileCommand,
    },
    /// Directory listing and removal.
    Fs {
        #[command(subcommand)]
        command: FsCommand,
    },
    /// Page-marker checks without returning the whole HTML.
    Page {
        #[command(subcommand)]
        command: PageCommand,
    },
    /// Read-only composite device inspection.
    Inspect(InspectArgs),
    /// Local update status and rollback.
    Update {
        #[command(subcommand)]
        command: UpdateCommand,
    },
    /// Break-glass operator stop/resume/status through the local loopback API.
    Operator {
        #[command(subcommand)]
        command: OperatorCli,
    },
    /// Native probes for runs.exec tests (command output, not JSON).
    Probe {
        #[command(subcommand)]
        command: ProbeCommand,
    },
    /// End the release's auto/leaked probe tasks, unregister self, sweep stale cleanup tasks and
    /// post the result to the receiver.
    ReleaseCleanup(ReleaseCleanupArgs),
}

// ─── service ────────────────────────────────────────────────────────────────────────────────────

#[derive(Subcommand, Debug)]
enum ServiceCommand {
    Status(ServiceNameArgs),
    Start(ServiceNameArgs),
    Stop(ServiceStopArgs),
    Wait(ServiceWaitArgs),
    EnsureRunning(ServiceEnsureArgs),
}

#[derive(Args, Debug)]
struct ServiceNameArgs {
    #[arg(long)]
    name: String,
}

#[derive(Args, Debug)]
struct ServiceStopArgs {
    #[arg(long)]
    name: String,
    #[arg(long = "timeout-ms", default_value_t = 30_000)]
    timeout_ms: u64,
}

#[derive(Args, Debug)]
struct ServiceWaitArgs {
    #[arg(long)]
    name: String,
    #[arg(long, value_enum, ignore_case = true)]
    state: service::DesiredState,
    #[arg(long = "timeout-ms", default_value_t = 30_000)]
    timeout_ms: u64,
}

#[derive(Args, Debug)]
struct ServiceEnsureArgs {
    #[arg(long)]
    name: String,
    #[arg(long = "timeout-ms", default_value_t = 30_000)]
    timeout_ms: u64,
}

// ─── task ───────────────────────────────────────────────────────────────────────────────────────

#[derive(Subcommand, Debug)]
enum TaskCommand {
    Status(TaskNameArgs),
    Action(TaskNameArgs),
    List(TaskListArgs),
    Register(TaskRegisterArgs),
    Start(TaskNameArgs),
    Unregister(TaskUnregisterArgs),
    Wait(TaskWaitArgs),
}

#[derive(Args, Debug)]
struct TaskNameArgs {
    #[arg(long)]
    name: String,
}

#[derive(Args, Debug)]
struct TaskListArgs {
    #[arg(long = "match")]
    match_substr: Option<String>,
}

#[derive(Args, Debug)]
struct TaskUnregisterArgs {
    #[arg(long)]
    name: String,
    #[arg(long = "if-present")]
    if_present: bool,
}

#[derive(Args, Debug)]
struct TaskWaitArgs {
    #[arg(long)]
    name: String,
    #[arg(long = "timeout-ms")]
    timeout_ms: u64,
    #[arg(long)]
    gone: bool,
}

#[derive(Args, Debug)]
struct TaskRegisterArgs {
    #[arg(long)]
    name: String,
    #[arg(long)]
    exe: PathBuf,
    #[arg(long = "arg", allow_hyphen_values = true)]
    arg: Vec<String>,
    #[arg(long = "args", allow_hyphen_values = true)]
    args: Option<String>,
    #[arg(long, value_enum, ignore_case = true)]
    principal: TaskPrincipalArg,
    #[arg(long)]
    user: Option<String>,
    #[arg(long = "run-level", value_enum, ignore_case = true)]
    run_level: TaskRunLevelArg,
    #[arg(long, value_parser = TaskTrigger::parse)]
    trigger: TaskTrigger,
    #[arg(long = "time-limit-minutes")]
    time_limit_minutes: Option<u32>,
    #[arg(long)]
    replace: bool,
}

// ─── repair ─────────────────────────────────────────────────────────────────────────────────────

#[derive(Subcommand, Debug)]
enum RepairCommand {
    Register(RepairArgs),
    Run(RepairArgs),
}

#[derive(Args, Debug)]
struct RepairArgs {
    #[arg(long)]
    install: PathBuf,
    #[arg(long)]
    data: PathBuf,
    #[arg(long, value_parser = parse_port)]
    port: u16,
    #[arg(long = "migrate-from")]
    migrate_from: Option<PathBuf>,
    #[arg(long = "seed-sidecar")]
    seed_sidecar: Option<PathBuf>,
}

// ─── cert / trust ───────────────────────────────────────────────────────────────────────────────

#[derive(Subcommand, Debug)]
enum CertCommand {
    #[command(name = "install-root")]
    InstallRoot(CertInstallArgs),
}

#[derive(Args, Debug)]
struct CertInstallArgs {
    #[arg(long)]
    file: PathBuf,
    #[arg(long)]
    sha256: String,
    #[arg(long, default_value = "root,trusted-publisher")]
    store: String,
}

#[derive(Subcommand, Debug)]
enum TrustCommand {
    Verify(TrustVerifyArgs),
}

#[derive(Args, Debug)]
struct TrustVerifyArgs {
    #[arg(long = "file", required = true)]
    file: Vec<PathBuf>,
    #[arg(long = "subject-contains")]
    subject_contains: String,
}

// ─── acl ────────────────────────────────────────────────────────────────────────────────────────

#[derive(Subcommand, Debug)]
enum AclCommand {
    Read(AclPathArgs),
    Apply(AclApplyArgs),
}

#[derive(Args, Debug)]
struct AclPathArgs {
    #[arg(long)]
    path: PathBuf,
}

#[derive(Args, Debug)]
struct AclApplyArgs {
    #[arg(long)]
    path: PathBuf,
    #[arg(long, value_enum, ignore_case = true)]
    profile: acl::AclProfile,
}

// ─── proc / session ─────────────────────────────────────────────────────────────────────────────

#[derive(Subcommand, Debug)]
enum ProcCommand {
    List(ProcListArgs),
    Kill(ProcKillArgs),
    Wait(ProcWaitArgs),
}

#[derive(Args, Debug)]
struct ProcListArgs {
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    cmdline: Option<String>,
    #[arg(long)]
    session: bool,
    #[arg(long)]
    owner: bool,
}

#[derive(Args, Debug)]
struct ProcKillArgs {
    #[arg(long)]
    pid: Option<u32>,
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    cmdline: Option<String>,
    #[arg(long)]
    install: Option<PathBuf>,
}

#[derive(Args, Debug)]
struct ProcWaitArgs {
    #[arg(long)]
    name: String,
    #[arg(long)]
    gone: bool,
    #[arg(long)]
    install: Option<PathBuf>,
    #[arg(long = "timeout-ms", default_value_t = 30_000)]
    timeout_ms: u64,
}

#[derive(Subcommand, Debug)]
enum SessionCommand {
    User,
}

// ─── http / download ────────────────────────────────────────────────────────────────────────────

#[derive(Subcommand, Debug)]
enum HttpCli {
    Get(HttpCommandArgs),
    Post(HttpCommandArgs),
    Wait(HttpWaitArgs),
}

#[derive(Args, Debug)]
struct HttpCommandArgs {
    #[arg(long)]
    url: String,
    #[arg(long)]
    origin: Option<String>,
    #[arg(long = "header")]
    header: Vec<String>,
    #[arg(long)]
    json: Option<String>,
    #[arg(long = "body-file")]
    body_file: Option<PathBuf>,
    #[arg(long = "timeout-ms", default_value_t = 10_000)]
    timeout_ms: u64,
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(Args, Debug)]
struct HttpWaitArgs {
    #[arg(long)]
    url: String,
    #[arg(long = "expect-version")]
    expect_version: Option<String>,
    #[arg(long = "expect-status", default_value_t = 200)]
    expect_status: u16,
    #[arg(long = "timeout-ms", default_value_t = 30_000)]
    timeout_ms: u64,
    #[arg(long = "interval-ms", default_value_t = 500)]
    interval_ms: u64,
}

#[derive(Args, Debug)]
struct DownloadArgs {
    #[arg(long)]
    url: String,
    #[arg(long)]
    out: PathBuf,
    #[arg(long)]
    sha256: String,
    #[arg(long = "timeout-ms", default_value_t = 600_000)]
    timeout_ms: u64,
}

// ─── file / fs ──────────────────────────────────────────────────────────────────────────────────

#[derive(Subcommand, Debug)]
enum FileCommand {
    Read(FileReadArgs),
    Hash(FilePathArgs),
    Tail(FileTailArgs),
    Stat(FilePathArgs),
    Rm(RmArgs),
}

#[derive(Args, Debug)]
struct FilePathArgs {
    #[arg(long)]
    path: PathBuf,
}

#[derive(Args, Debug)]
struct FileReadArgs {
    #[arg(long)]
    path: PathBuf,
    #[arg(long, default_value_t = 0)]
    offset: u64,
    #[arg(long, default_value_t = 65_536)]
    limit: u64,
    #[arg(long)]
    base64: bool,
}

#[derive(Args, Debug)]
struct FileTailArgs {
    #[arg(long)]
    path: PathBuf,
    #[arg(long, default_value_t = 8_192)]
    bytes: u64,
}

#[derive(Args, Debug)]
struct RmArgs {
    #[arg(value_name = "PATH")]
    positional: Option<PathBuf>,
    #[arg(long)]
    path: Option<PathBuf>,
    #[arg(long)]
    recursive: bool,
    #[arg(long = "if-present")]
    if_present: bool,
}

#[derive(Subcommand, Debug)]
enum FsCommand {
    List(FsListArgs),
    Rm(RmArgs),
}

#[derive(Args, Debug)]
struct FsListArgs {
    #[arg(long)]
    path: PathBuf,
    #[arg(long)]
    recursive: bool,
    #[arg(long = "counts-only")]
    counts_only: bool,
}

fn resolve_rm_path(args: &RmArgs) -> CliResult<PathBuf> {
    match (&args.positional, &args.path) {
        (Some(path), None) | (None, Some(path)) => Ok(path.clone()),
        (Some(_), Some(_)) => Err(CliError::usage(
            "conflicting_path",
            "pass the path either positionally or with --path, not both",
        )),
        (None, None) => Err(CliError::usage(
            "missing_path",
            "rm needs a path (positional or --path)",
        )),
    }
}

// ─── page / inspect / update / operator / probe ─────────────────────────────────────────────────

#[derive(Subcommand, Debug)]
enum PageCommand {
    Check(PageCheckArgs),
}

#[derive(Args, Debug)]
struct PageCheckArgs {
    #[arg(long)]
    url: String,
    #[arg(long = "marker", required = true)]
    marker: Vec<String>,
    #[arg(long = "timeout-ms", default_value_t = 20_000)]
    timeout_ms: u64,
}

#[derive(Args, Debug)]
struct InspectArgs {
    #[arg(long)]
    install: PathBuf,
    #[arg(long, default_value_t = 18080, value_parser = parse_port)]
    port: u16,
    #[arg(long)]
    page: bool,
    #[arg(long)]
    setup: Option<PathBuf>,
    #[arg(long = "task-match")]
    task_match: Option<String>,
    #[arg(long = "marker")]
    marker: Vec<String>,
}

#[derive(Subcommand, Debug)]
enum UpdateCommand {
    Status(UpdateStatusArgs),
    Rollback(UpdateRollbackArgs),
}

#[derive(Args, Debug)]
struct UpdateStatusArgs {
    #[arg(long, value_parser = parse_port)]
    port: u16,
}

#[derive(Args, Debug)]
struct UpdateRollbackArgs {
    #[arg(long, value_parser = parse_port)]
    port: u16,
    #[arg(long)]
    result: Option<PathBuf>,
}

#[derive(Subcommand, Debug)]
enum OperatorCli {
    Stop(OperatorArgs),
    Resume(OperatorArgs),
    Status(OperatorStatusArgs),
}

#[derive(Args, Debug)]
struct OperatorArgs {
    #[arg(long)]
    task: Option<String>,
    #[arg(long)]
    reason: Option<String>,
    #[arg(long, default_value_t = 7737, value_parser = parse_port)]
    port: u16,
    #[arg(long = "delay-seconds", default_value_t = 0)]
    delay_seconds: u64,
    #[arg(long)]
    result: Option<PathBuf>,
}

#[derive(Args, Debug)]
struct OperatorStatusArgs {
    #[arg(long, default_value_t = 7737, value_parser = parse_port)]
    port: u16,
}

#[derive(Args, Debug)]
struct ReleaseCleanupArgs {
    #[arg(long = "cutoff-ms")]
    cutoff_ms: u64,
    #[arg(long)]
    label: String,
    #[arg(long = "receiver-url")]
    receiver_url: String,
    #[arg(long = "task-name")]
    task_name: String,
    #[arg(long, default_value_t = 18080, value_parser = parse_port)]
    port: u16,
}

#[derive(Subcommand, Debug)]
enum ProbeCommand {
    Echo(ProbeEchoArgs),
    Sleep(ProbeSleepArgs),
    Encoding,
}

#[derive(Args, Debug)]
struct ProbeEchoArgs {
    #[arg(long)]
    text: String,
    #[arg(long = "exit-code", default_value_t = 0, allow_hyphen_values = true)]
    exit_code: i32,
}

#[derive(Args, Debug)]
struct ProbeSleepArgs {
    #[arg(long, value_parser = probe::parse_seconds, allow_hyphen_values = true)]
    seconds: f64,
    #[arg(long)]
    before: Option<String>,
    #[arg(long)]
    after: Option<String>,
}

// ─── dispatch ───────────────────────────────────────────────────────────────────────────────────

fn repair_config(args: &RepairArgs) -> repair::RepairConfig {
    let mut config = repair::RepairConfig::new(args.install.clone(), args.data.clone(), args.port);
    if let Some(migrate_from) = &args.migrate_from {
        config = config.with_migrate_from(migrate_from.clone());
    }
    if let Some(seed) = &args.seed_sidecar {
        config = config.with_seed_sidecar(seed.clone());
    }
    config
}

fn dispatch(command: Command) -> CliResult<Outcome> {
    match command {
        Command::Version => Ok(Outcome::Json(ok(json!({
            "name": crate::BIN_NAME,
            "version": crate::VERSION,
            "os": std::env::consts::OS,
        })))),
        Command::Service { command } => dispatch_service(command),
        Command::Task { command } => dispatch_task(command),
        Command::Repair { command } => dispatch_repair(command),
        Command::Cert { command } => match command {
            CertCommand::InstallRoot(args) => {
                let document = cert::install_root(&args.file, &args.sha256, &args.store)?;
                Ok(Outcome::Json(document))
            }
        },
        Command::Trust { command } => match command {
            TrustCommand::Verify(args) => {
                let document = trust::verify(&args.file, &args.subject_contains)?;
                Ok(Outcome::Json(document))
            }
        },
        Command::Acl { command } => match command {
            AclCommand::Read(args) => Ok(Outcome::Json(acl::read(&args.path)?)),
            AclCommand::Apply(args) => Ok(Outcome::Json(acl::apply(&args.path, args.profile)?)),
        },
        Command::Proc { command } => dispatch_proc(command),
        Command::Session { command } => match command {
            SessionCommand::User => Ok(Outcome::Json(procmod::session_user()?)),
        },
        Command::Http { command } => dispatch_http(command),
        Command::Download(args) => {
            let document = http::download(&args.url, &args.out, &args.sha256, args.timeout_ms)?;
            Ok(Outcome::Json(document))
        }
        Command::File { command } => dispatch_file(command),
        Command::Fs { command } => dispatch_fs(command),
        Command::Page { command } => match command {
            PageCommand::Check(args) => {
                let document = page::check(&args.url, &args.marker, args.timeout_ms)?;
                Ok(Outcome::Json(document))
            }
        },
        Command::Inspect(args) => {
            let command = inspect::InspectCommand {
                install: args.install,
                port: args.port,
                page: args.page,
                setup: args.setup,
                task_match: args.task_match,
                markers: args.marker,
            };
            Ok(Outcome::Json(inspect::inspect(&command)?))
        }
        Command::Update { command } => dispatch_update(command),
        Command::Operator { command } => dispatch_operator(command),
        Command::Probe { command } => dispatch_probe(command),
        Command::ReleaseCleanup(args) => {
            let command = release_cleanup::ReleaseCleanupCommand {
                cutoff_ms: args.cutoff_ms,
                label: args.label,
                receiver_url: args.receiver_url,
                port: args.port,
                task_name: args.task_name,
            };
            let (document, exit) = release_cleanup::run(&command);
            Ok(Outcome::JsonExit(document, exit))
        }
    }
}

fn dispatch_service(command: ServiceCommand) -> CliResult<Outcome> {
    let document = match command {
        ServiceCommand::Status(args) => service::status(&args.name)?,
        ServiceCommand::Start(args) => service::start(&args.name, service::DEFAULT_TIMEOUT_MS)?,
        ServiceCommand::Stop(args) => service::stop(&args.name, args.timeout_ms)?,
        ServiceCommand::Wait(args) => service::wait(&args.name, args.state, args.timeout_ms)?,
        ServiceCommand::EnsureRunning(args) => {
            service::ensure_running(&args.name, args.timeout_ms)?
        }
    };
    Ok(Outcome::Json(document))
}

fn dispatch_task(command: TaskCommand) -> CliResult<Outcome> {
    match command {
        TaskCommand::Status(args) => {
            let info = task::query(&args.name)?;
            Ok(Outcome::Json(task::status_document(
                &args.name,
                info.as_ref(),
            )))
        }
        TaskCommand::Action(args) => match task::query(&args.name)? {
            Some(info) => Ok(Outcome::Json(task::action_document(&args.name, &info))),
            None => Err(CliError::refused(
                "not_found",
                format!("task {} is not registered", args.name),
            )
            .with_extra(json!({ "name": args.name }))),
        },
        TaskCommand::List(args) => {
            let tasks = task::list(args.match_substr.as_deref())?;
            Ok(Outcome::Json(task::list_document(&tasks)))
        }
        TaskCommand::Register(args) => {
            let arguments = match (&args.args, args.arg.is_empty()) {
                (Some(_), false) => {
                    return Err(CliError::usage(
                        "conflicting_args",
                        "use either --arg (repeatable) or --args (verbatim), not both",
                    ))
                }
                (Some(raw), true) => raw.clone(),
                (None, _) => crate::args::join_windows_args(&args.arg),
            };
            let principal = match args.principal {
                TaskPrincipalArg::System => task::Principal::System,
                TaskPrincipalArg::Interactive => {
                    let user = args
                        .user
                        .clone()
                        .filter(|user| !user.trim().is_empty())
                        .ok_or_else(|| {
                            CliError::usage(
                                "missing_user",
                                "--principal interactive needs --user DOMAIN\\user",
                            )
                        })?;
                    task::Principal::Interactive(user)
                }
            };
            let run_level = match args.run_level {
                TaskRunLevelArg::Highest => task::RunLevel::Highest,
                TaskRunLevelArg::Limited => task::RunLevel::Limited,
            };
            let action = TaskAction {
                path: args.exe.display().to_string(),
                arguments,
            };
            let spec = TaskRegistration {
                name: args.name.clone(),
                action: action.clone(),
                principal,
                run_level,
                trigger: args.trigger,
                time_limit_minutes: args.time_limit_minutes,
                replace: args.replace,
            };
            task::register(&spec)?;
            Ok(Outcome::Json(ok(json!({
                "name": args.name,
                "action": action.as_json(),
            }))))
        }
        TaskCommand::Start(args) => {
            task::start(&args.name)?;
            Ok(Outcome::Json(ok(json!({
                "name": args.name,
                "started": true,
            }))))
        }
        TaskCommand::Unregister(args) => {
            let removed = task::unregister(&args.name, args.if_present)?;
            Ok(Outcome::Json(ok(json!({
                "name": args.name,
                "removed": removed,
            }))))
        }
        TaskCommand::Wait(args) => {
            let outcome = task::wait(&args.name, args.gone, args.timeout_ms)?;
            Ok(Outcome::Json(task::wait_document(
                &args.name, &outcome, args.gone,
            )))
        }
    }
}

fn dispatch_repair(command: RepairCommand) -> CliResult<Outcome> {
    match command {
        RepairCommand::Register(args) => {
            let config = repair_config(&args);
            let outcome = repair::ensure_task(&config);
            let document = repair::register_outcome_document(&config, &outcome)?;
            Ok(Outcome::Json(document))
        }
        RepairCommand::Run(args) => {
            let config = repair_config(&args);
            Ok(Outcome::Json(repair::run(&config)?))
        }
    }
}

fn dispatch_proc(command: ProcCommand) -> CliResult<Outcome> {
    match command {
        ProcCommand::List(args) => {
            let document = procmod::list(
                args.name.as_deref(),
                args.cmdline.as_deref(),
                args.session,
                args.owner,
            )?;
            Ok(Outcome::Json(document))
        }
        ProcCommand::Kill(args) => {
            match (&args.pid, &args.name) {
                (Some(_), Some(_)) => {
                    return Err(CliError::usage(
                        "conflicting_target",
                        "pass either --pid or --name, not both",
                    ))
                }
                (None, None) => {
                    return Err(CliError::usage(
                        "missing_target",
                        "proc kill needs --pid or --name PATTERN",
                    ))
                }
                (Some(_), None) if args.cmdline.is_some() => {
                    return Err(CliError::usage(
                        "unused_cmdline",
                        "--cmdline filters --name matches and cannot be used with --pid",
                    ))
                }
                _ => {}
            }
            let document = procmod::kill(
                args.pid,
                args.name.as_deref(),
                args.cmdline.as_deref(),
                args.install.as_deref(),
            )?;
            Ok(Outcome::Json(document))
        }
        ProcCommand::Wait(args) => {
            if !args.gone {
                return Err(CliError::usage(
                    "missing_gone",
                    "proc wait waits for the process to disappear; pass --gone",
                ));
            }
            let document =
                procmod::wait_gone(&args.name, args.install.as_deref(), args.timeout_ms)?;
            Ok(Outcome::Json(document))
        }
    }
}

fn dispatch_http(command: HttpCli) -> CliResult<Outcome> {
    match command {
        HttpCli::Get(args) => {
            let document = http::http_command(&http::HttpCommand {
                method: http::HttpMethod::Get,
                url: args.url,
                origin: args.origin,
                headers: args.header,
                json: args.json,
                body_file: args.body_file,
                timeout_ms: args.timeout_ms,
                out: args.out,
            })?;
            Ok(Outcome::Json(document))
        }
        HttpCli::Post(args) => {
            let document = http::http_command(&http::HttpCommand {
                method: http::HttpMethod::Post,
                url: args.url,
                origin: args.origin,
                headers: args.header,
                json: args.json,
                body_file: args.body_file,
                timeout_ms: args.timeout_ms,
                out: args.out,
            })?;
            Ok(Outcome::Json(document))
        }
        HttpCli::Wait(args) => {
            let document = http::wait(
                &args.url,
                args.expect_version.as_deref(),
                args.expect_status,
                args.timeout_ms,
                args.interval_ms,
            )?;
            Ok(Outcome::Json(document))
        }
    }
}

fn dispatch_file(command: FileCommand) -> CliResult<Outcome> {
    let document = match command {
        FileCommand::Read(args) => fsops::read(&args.path, args.offset, args.limit, args.base64)?,
        FileCommand::Hash(args) => fsops::hash(&args.path)?,
        FileCommand::Tail(args) => fsops::tail(&args.path, args.bytes)?,
        FileCommand::Stat(args) => fsops::stat(&args.path)?,
        FileCommand::Rm(args) => {
            let path = resolve_rm_path(&args)?;
            fsops::remove(&path, args.recursive, args.if_present)?
        }
    };
    Ok(Outcome::Json(document))
}

fn dispatch_fs(command: FsCommand) -> CliResult<Outcome> {
    let document = match command {
        FsCommand::List(args) => fsops::list(&args.path, args.recursive, args.counts_only)?,
        FsCommand::Rm(args) => {
            let path = resolve_rm_path(&args)?;
            fsops::remove(&path, args.recursive, args.if_present)?
        }
    };
    Ok(Outcome::Json(document))
}

fn dispatch_update(command: UpdateCommand) -> CliResult<Outcome> {
    match command {
        UpdateCommand::Status(args) => {
            let document = update::status(args.port)?;
            Ok(Outcome::Json(document))
        }
        UpdateCommand::Rollback(args) => {
            let (document, exit) = update::rollback(args.port, args.result.as_deref());
            Ok(Outcome::JsonExit(document, exit))
        }
    }
}

fn dispatch_operator(command: OperatorCli) -> CliResult<Outcome> {
    let (document, exit) = match command {
        OperatorCli::Stop(args) => operator::run(&operator::OperatorCommand {
            action: operator::OperatorAction::Stop,
            task: args.task,
            reason: args.reason,
            port: args.port,
            delay_seconds: args.delay_seconds,
            result: args.result,
        }),
        OperatorCli::Resume(args) => operator::run(&operator::OperatorCommand {
            action: operator::OperatorAction::Resume,
            task: args.task,
            reason: args.reason,
            port: args.port,
            delay_seconds: args.delay_seconds,
            result: args.result,
        }),
        OperatorCli::Status(args) => operator::run(&operator::OperatorCommand {
            action: operator::OperatorAction::Status,
            task: None,
            reason: None,
            port: args.port,
            delay_seconds: 0,
            result: None,
        }),
    };
    Ok(Outcome::JsonExit(document, exit))
}

fn dispatch_probe(command: ProbeCommand) -> CliResult<Outcome> {
    match command {
        ProbeCommand::Echo(args) => Ok(Outcome::Plain(probe::echo(&args.text, args.exit_code))),
        ProbeCommand::Sleep(args) => {
            probe::sleep(args.seconds, args.before.as_deref(), args.after.as_deref());
            Ok(Outcome::Plain(0))
        }
        ProbeCommand::Encoding => {
            #[cfg(windows)]
            {
                match probe::encoding() {
                    Ok(()) => Ok(Outcome::Plain(0)),
                    Err(message) => Err(CliError::failure("encoding_failed", message)),
                }
            }
            #[cfg(not(windows))]
            {
                Err(CliError::unsupported("probe encoding"))
            }
        }
    }
}

/// A marker list parsed for `inspect` (shared with `page check`).
pub fn parse_markers_for_inspect(markers: &[String]) -> CliResult<Vec<(String, String)>> {
    page::parse_markers(markers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn parse(args: &[&str]) -> Cli {
        let mut argv = vec!["summrise-ops"];
        argv.extend_from_slice(args);
        Cli::try_parse_from(argv).unwrap()
    }

    #[test]
    fn clap_accepts_hyphen_leading_arg_values() {
        let cli = parse(&[
            "task",
            "register",
            "--name",
            "SummriseShellStart",
            "--exe",
            "C:\\Program Files\\Summrise\\summrise-launch.exe",
            "--arg",
            "--start-shell",
            "--arg",
            "--install",
            "--arg",
            "C:\\Program Files\\Summrise",
            "--principal",
            "system",
            "--run-level",
            "highest",
            "--trigger",
            "onstart",
            "--replace",
        ]);
        match cli.command {
            Command::Task {
                command: TaskCommand::Register(args),
            } => {
                assert_eq!(
                    args.arg,
                    vec![
                        "--start-shell".to_owned(),
                        "--install".to_owned(),
                        "C:\\Program Files\\Summrise".to_owned()
                    ]
                );
                assert!(args.replace);
                assert_eq!(args.trigger, TaskTrigger::OnStart);
            }
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn clap_accepts_equals_form_and_slash_values_for_relay() {
        let cli = parse(&[
            "task",
            "register",
            "--name",
            "SummriseSetupRelay",
            "--exe",
            "C:\\Temp\\setup.exe",
            "--arg",
            "/S",
            "--arg",
            "/RELAYED",
            "--principal",
            "system",
            "--run-level",
            "highest",
            "--trigger",
            "onstart",
            "--replace",
        ]);
        match cli.command {
            Command::Task {
                command: TaskCommand::Register(args),
            } => {
                assert_eq!(args.arg, vec!["/S".to_owned(), "/RELAYED".to_owned()]);
            }
            other => panic!("unexpected parse: {other:?}"),
        }
        let cli = parse(&[
            "task",
            "register",
            "--name",
            "X",
            "--exe",
            "C:\\x.exe",
            "--arg=--start-shell",
            "--principal",
            "interactive",
            "--user",
            "DOMAIN\\user",
            "--run-level",
            "limited",
            "--trigger",
            "once",
            "--time-limit-minutes",
            "25",
        ]);
        match cli.command {
            Command::Task {
                command: TaskCommand::Register(args),
            } => {
                assert_eq!(args.arg, vec!["--start-shell".to_owned()]);
                assert_eq!(args.user.as_deref(), Some("DOMAIN\\user"));
                assert_eq!(args.trigger, TaskTrigger::Once);
                assert_eq!(args.time_limit_minutes, Some(25));
                assert!(!args.replace);
            }
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn clap_accepts_operator_and_update_flags() {
        let cli = parse(&[
            "operator",
            "stop",
            "--task",
            "task-1",
            "--reason",
            "operator_stop",
            "--port",
            "18080",
            "--delay-seconds",
            "3",
            "--result",
            "C:\\Temp\\stop.json",
        ]);
        match cli.command {
            Command::Operator {
                command: OperatorCli::Stop(args),
            } => {
                assert_eq!(args.task.as_deref(), Some("task-1"));
                assert_eq!(args.port, 18080);
                assert_eq!(args.delay_seconds, 3);
                assert_eq!(
                    args.result.as_deref(),
                    Some(Path::new("C:\\Temp\\stop.json"))
                );
            }
            other => panic!("unexpected parse: {other:?}"),
        }
        let cli = parse(&[
            "update", "rollback", "--port", "18080", "--result", "r.json",
        ]);
        match cli.command {
            Command::Update {
                command: UpdateCommand::Rollback(args),
            } => {
                assert_eq!(args.port, 18080);
                assert_eq!(args.result.as_deref(), Some(Path::new("r.json")));
            }
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn clap_accepts_inspect_markers_and_page_markers() {
        let cli = parse(&[
            "inspect",
            "--install",
            "C:\\Summrise",
            "--page",
            "--marker",
            "k=中文",
            "--marker",
            "a=b=c",
            "--task-match",
            "Summrise",
        ]);
        match cli.command {
            Command::Inspect(args) => {
                assert!(args.page);
                assert_eq!(args.marker.len(), 2);
                assert_eq!(args.port, 18080);
            }
            other => panic!("unexpected parse: {other:?}"),
        }
        let cli = parse(&[
            "page",
            "check",
            "--url",
            "http://127.0.0.1:18080/",
            "--marker",
            "k=v",
        ]);
        match cli.command {
            Command::Page {
                command: PageCommand::Check(args),
            } => assert_eq!(args.marker, vec!["k=v".to_owned()]),
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn clap_accepts_file_and_rm_forms() {
        let cli = parse(&["file", "rm", "C:\\Temp\\x", "--recursive", "--if-present"]);
        match cli.command {
            Command::File {
                command: FileCommand::Rm(args),
            } => {
                assert_eq!(args.positional.as_deref(), Some(Path::new("C:\\Temp\\x")));
                assert!(args.recursive);
                assert!(args.if_present);
            }
            other => panic!("unexpected parse: {other:?}"),
        }
        let cli = parse(&["fs", "rm", "--path", "x"]);
        match cli.command {
            Command::Fs {
                command: FsCommand::Rm(args),
            } => assert!(args.positional.is_none() && args.path.is_some()),
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn clap_accepts_probe_sleep_and_negative_exit_code() {
        let cli = parse(&[
            "probe",
            "sleep",
            "--seconds",
            "0.25",
            "--before",
            "early-tail",
            "--after",
            "late-tail",
        ]);
        match cli.command {
            Command::Probe {
                command: ProbeCommand::Sleep(args),
            } => assert_eq!(args.seconds, 0.25),
            other => panic!("unexpected parse: {other:?}"),
        }
        let cli = parse(&["probe", "echo", "--text", "hi", "--exit-code", "-3"]);
        match cli.command {
            Command::Probe {
                command: ProbeCommand::Echo(args),
            } => assert_eq!(args.exit_code, -3),
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn trigger_parser_errors_are_clap_usage() {
        let mut argv = vec!["summrise-ops"];
        argv.extend_from_slice(&[
            "task",
            "register",
            "--name",
            "X",
            "--exe",
            "C:\\x.exe",
            "--principal",
            "system",
            "--run-level",
            "highest",
            "--trigger",
            "daily",
        ]);
        let error = Cli::try_parse_from(argv).unwrap_err();
        assert_eq!(error.exit_code(), 2);
    }

    #[test]
    fn clap_accepts_release_cleanup() {
        let cli = parse(&[
            "release-cleanup",
            "--cutoff-ms",
            "1798329600000",
            "--label",
            "9vh",
            "--receiver-url",
            "http://100.85.163.159:18999/result-9vh",
            "--task-name",
            "LeadCleanup223",
        ]);
        match cli.command {
            Command::ReleaseCleanup(args) => {
                assert_eq!(args.cutoff_ms, 1_798_329_600_000);
                assert_eq!(args.label, "9vh");
                assert_eq!(args.port, 18080);
                assert_eq!(args.receiver_url, "http://100.85.163.159:18999/result-9vh");
                assert_eq!(args.task_name, "LeadCleanup223");
            }
            other => panic!("unexpected parse: {other:?}"),
        }
    }

    #[test]
    fn release_cleanup_requires_task_name() {
        let mut argv = vec!["summrise-ops"];
        argv.extend_from_slice(&[
            "release-cleanup",
            "--cutoff-ms",
            "1798329600000",
            "--label",
            "9vh",
            "--receiver-url",
            "http://100.85.163.159:18999/result-9vh",
        ]);
        let error = Cli::try_parse_from(argv).unwrap_err();
        assert_eq!(error.exit_code(), 2);
        assert!(error.to_string().contains("--task-name"));
    }

    #[test]
    fn dispatch_version_is_json() {
        let outcome = dispatch(Command::Version).unwrap();
        match outcome {
            Outcome::Json(document) => {
                assert_eq!(document["ok"], json!(true));
                assert_eq!(document["name"], json!("summrise-ops"));
                assert_eq!(document["version"], json!(crate::VERSION));
                assert_eq!(document["os"], json!(std::env::consts::OS));
            }
            _ => panic!("expected JSON"),
        }
    }
}
