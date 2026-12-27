//! Native Windows operations for Summrise.
//!
//! One crate, one binary (`summrise-ops`) and one library (`summrise_ops`). It owns the OS effects
//! the product used to shell out for: Task Scheduler through COM, SCM services, certificate/WinTrust
//! install and verification, ACL read/apply, process/session enumeration and termination, WinHTTP,
//! files, page-marker checks, the read-only `inspect` composite, update/operator local API calls and
//! test probes. No subcommand starts PowerShell, `cmd`, `schtasks`, `sc`, `icacls`, `taskkill`,
//! `tasklist`, `findstr`, `curl` or any other OS utility.
//!
//! Output contract: each ordinary subcommand writes one compact JSON object to stdout
//! (`{"ok":true,...}` or `{"ok":false,"error":{"code":"...","message":"..."}}`); exit codes are 0
//! done, 2 usage, 3 refused/not found/mismatch, 4 OS/API failure or timeout. `probe echo|sleep|
//! encoding` are the deliberate command-output exceptions.
//!
//! Windows-only code is under `#[cfg(windows)]`; on other platforms the crate still builds and
//! tests, and Windows-only commands return exit 4 `unsupported_platform`.

pub mod acl;
pub mod args;
pub mod cert;
pub mod cli;
pub mod error;
pub mod fsops;
pub mod glob;
pub mod http;
pub mod inspect;
pub mod operator;
pub mod page;
pub mod probe;
pub mod proc;
pub mod release_cleanup;
pub mod repair;
pub mod service;
pub mod task;
pub mod timeutil;
pub mod trust;
pub mod update;

/// The workspace package version of this binary.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The binary name as the CLI reports it.
pub const BIN_NAME: &str = "summrise-ops";
