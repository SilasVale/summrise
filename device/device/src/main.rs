//! `summrise-device` — the app runtime (design §4.1, §4.2).
//!
//! The launcher owns the app binary; this process owns everything the app is for: the state file,
//! the loopback API, the update stager and the swap request. It reads its configuration once,
//! records its start, and serves until it is stopped. When `--console-url` and
//! `--console-token-file` are both configured it also keeps the outbound console channel, which is
//! the operator's remote MCP path (design §5.2); when `--mesh-broker` is configured it joins the
//! mesh, publishes where it can be reached and serves the same MCP surface to a peer (the same
//! section's target). Without those flags the device is local-only, as before.
//! The hidden `--stage` mode runs the stager and hands the release to the launcher — the supervisor's
//! `swap.request.json` on a pre-versioned install, the launcher's `--apply` under `current.txt` — for
//! the Windows lifecycle test and for a human reproducing a refusal without an HTTP client. The
//! hidden `--check-update <url>` mode fetches a signed release document, verifies and stages it, and
//! makes the same handoff. The `--enroll <console-url> <code>` mode registers
//! this device with the operator's console before a supervised install: it writes the registration
//! token and merges the console link the service reads at start.

#![forbid(unsafe_code)]

mod activity_contract;
mod browse;
mod capabilities;
mod ceremony;
mod check_record;
mod config;
mod console;
mod console_entry;
mod control_broadcast;
mod enroll;
mod entry;
mod event_log;
mod files_baseline;
mod fsutil;
mod helper;
mod host;
mod http;
mod hub;
mod identity;
mod live_resource;
mod lock;
mod mcp;
mod mesh;
mod node;
mod ops_console;
mod panel;
mod panel_file_diff;
mod panel_ops;
mod panel_workspace;
mod principal;
// The supervised plugin subsystem is its own crate; the alias keeps every `crate::plugins::...`
// path in this binary unchanged.
pub use summrise_plugin_host as plugins;
mod remote;
mod repair_task;
mod restart;
mod restarts;
mod revocations;
mod runs_dedupe;
mod runs_exit;
mod runs_live;
mod runs_pending;
mod serve;
mod store;
#[cfg(test)]
mod test_support;
mod txns;
mod update;
mod update_check;
mod update_source;
mod updater;
mod watchdog;
mod winsys;

use std::ffi::OsString;
use std::process::ExitCode;

use config::Config;
use serve::{
    check_update_exit_code, check_update_from_args, clear_update_source_from_args,
    report_check_update, report_swap, set_update_source_from_args, stage_from_args,
    CheckUpdateModeError, StageModeError, BASELINE_SIDECAR,
};

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // `--help` lists the serving and one-shot modes (including the custody ceremony flags)
    // before any configuration is required: an operator checks the landed CLI first.
    if matches!(
        args.first().and_then(|argument| argument.to_str()),
        Some("--help" | "-h" | "help")
    ) {
        println!("{}", ceremony::help_text());
        return ExitCode::SUCCESS;
    }
    // The offline custody ceremony (subkey init, holder signing, stopped-hub epoch bump) is a
    // one-shot before serving: it never starts a listener and never reads `--install`.
    if ceremony::is_ceremony(&args) {
        return ceremony::ceremony_main(&args).await;
    }
    // The hub-move designation is a one-shot; `hub` owns the flag, inventory and exit code.
    if hub::is_designate(&args) {
        return hub::designate_main(&args).await;
    }
    if args.first().and_then(|argument| argument.to_str()) == Some("--stage") {
        return match stage_from_args(&args[1..]) {
            Ok(result) => {
                report_swap(&result);
                ExitCode::from(result.outcome.exit_code())
            }
            Err(StageModeError::Usage) => {
                eprintln!(
                    "summrise-device: --stage needs <artifact> <manifest.json> \
                     [--install <install>] [--data <data>] [--force-reinstall <sha256>] \
                     (the rolled-back guard reads the state document only when --data is given)"
                );
                ExitCode::from(2)
            }
            Err(StageModeError::Refused(reason)) => {
                eprintln!("summrise-device: refusing the update: {reason}");
                ExitCode::from(4)
            }
            Err(StageModeError::Failed(error)) => {
                eprintln!("summrise-device: {error}");
                ExitCode::FAILURE
            }
        };
    }
    if args.first().and_then(|argument| argument.to_str()) == Some("--check-record") {
        return match check_record::from_args(&args[1..]) {
            Ok(facts) => {
                println!("{facts}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("summrise-device: {error}");
                ExitCode::from(2)
            }
        };
    }
    if args.first().and_then(|argument| argument.to_str()) == Some("--browse-broker") {
        return match browse::from_args(&args[1..]).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("summrise-device: --browse-broker: {error}");
                ExitCode::from(2)
            }
        };
    }
    if args.first().and_then(|argument| argument.to_str()) == Some("--check-update") {
        let result = check_update_from_args(&args[1..]).await;
        match &result {
            Ok(outcome) => report_check_update(outcome),
            Err(CheckUpdateModeError::Usage) => eprintln!(
                "summrise-device: --check-update needs <url> [--channel stable|canary] \
                 [--revocations <url>] [--install <install>] [--data <data>] \
                 [--force-reinstall <sha256>]"
            ),
            Err(CheckUpdateModeError::MissingData) => eprintln!(
                "summrise-device: cannot read the installed release and its rollback memory; \
                 pass --data <data> (or set SUMMRISE_DATA) naming the directory that holds \
                 state.json — <install>/baseline/current/{BASELINE_SIDECAR} carries no rollback \
                 memory, so it cannot replace the state document"
            ),
            Err(CheckUpdateModeError::Refused(reason))
            | Err(CheckUpdateModeError::Failed(reason)) => {
                eprintln!("summrise-device: {reason}");
            }
        }
        return ExitCode::from(check_update_exit_code(&result));
    }
    if args.first().and_then(|argument| argument.to_str()) == Some("--set-update-source") {
        return set_update_source_from_args(&args[1..]);
    }
    if args.first().and_then(|argument| argument.to_str()) == Some("--update-source-clear") {
        return clear_update_source_from_args(&args[1..]);
    }
    if args.first().and_then(|argument| argument.to_str()) == Some("--enroll") {
        return match enroll::enroll_from_args(&args[1..]).await {
            Ok(enrollment) => {
                println!("enrolled {}", enrollment.id);
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("summrise-device: {error}");
                ExitCode::from(error.exit_code())
            }
        };
    }

    let config = match Config::from_args() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("summrise-device: {error}");
            return ExitCode::from(2);
        }
    };

    match serve::run(config).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("summrise-device: {error}");
            ExitCode::FAILURE
        }
    }
}
