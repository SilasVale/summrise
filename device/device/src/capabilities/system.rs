//! The system capability: what this machine is running, and whether it can reach a host.
//!
//! These are the two questions an operator asks a device that misbehaves — "what is eating this
//! machine" and "can it actually reach the thing it says it cannot" — and both are answered from the
//! device's own kernel rather than by asking another machine.
//!
//! **Processes are the platform's, so there are two implementations and one contract.** The list is
//! a snapshot: pid, executable name, resident memory in KiB. A process the platform will not let us
//! open reports `0` memory rather than being omitted, because a list that hides a protected process
//! answers a different question than "what is running".
//!
//! **Killing is a decision with a blast radius**, so the caller names exactly one target — a pid or
//! an exact name — and the result says which pids were signalled and which could not be. The
//! device's own process is refused by name: a tool that can end the caller should not be a way to
//! end the device by accident.
//!
//! **The network test is TCP, not ICMP.** A raw socket needs elevation the device does not have and
//! should not ask for; a TCP connect is the question that matters to a device ("can I reach this
//! port") and it is the same probe `monitor` makes, which means a failure is comparable across the
//! two rather than being two different kinds of "down". A name that does not resolve is an error; a
//! connection that is refused is data — the addresses resolved and the reason it failed.

use std::time::Duration;

mod machine;

pub use machine::*;

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    use super::*;

    #[test]
    fn the_list_names_this_test_process() {
        let found = processes(None).expect("the platform can list its own processes");
        let me = std::process::id();
        assert!(
            found.iter().any(|process| process.pid == me),
            "the test's own pid is in the list"
        );
    }

    #[test]
    fn a_filter_that_matches_nothing_lists_nothing() {
        let found = processes(Some("summrise-no-such-executable")).expect("a list");
        assert!(found.is_empty());
    }

    #[test]
    fn tests_support_a_kill_by_pid_and_by_name() {
        let (mut child, _, first_dir) = long_child("a");
        let pid = child.id();
        let report = kill(Some(pid), None).expect("the child can be ended");
        assert_eq!(report.killed, vec![pid], "{report:?}");

        let (mut second, name, second_dir) = long_child("b");
        let report = kill(None, Some(&name)).expect("the name resolves to the child");
        assert_eq!(
            report.killed,
            vec![second.id()],
            "the unique name killed exactly the fixture: {report:?}"
        );
        for child in [&mut child, &mut second] {
            wait_until_gone(child);
        }
        std::fs::remove_dir_all(first_dir).ok();
        std::fs::remove_dir_all(second_dir).ok();
    }

    #[test]
    fn a_kill_with_no_target_is_refused() {
        assert!(matches!(kill(None, None), Err(SystemError::NoTarget)));
        assert!(matches!(
            kill(Some(1), Some("x")),
            Err(SystemError::TwoTargets)
        ));
        assert!(matches!(
            kill(None, Some("summrise-no-such-executable")),
            Err(SystemError::NoMatch(_))
        ));
    }

    #[test]
    fn protected_processes_are_refused_before_any_signal() {
        for pid in [0, 1, 4] {
            assert!(
                matches!(kill(Some(pid), None), Err(SystemError::Protected { .. })),
                "pid {pid} must be protected"
            );
        }
        for name in ["System", "csrss.exe", "lsass.exe", "systemd"] {
            assert!(
                matches!(kill(None, Some(name)), Err(SystemError::Protected { .. })),
                "{name} must be protected"
            );
        }
    }

    #[test]
    fn a_connection_to_a_listening_port_is_reported_with_its_latency() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
        let port = listener.local_addr().expect("the port").port();
        let accept = std::thread::spawn(move || {
            let _ = listener.accept();
        });

        let report = net_test("127.0.0.1", port, Duration::from_secs(5)).expect("a test runs");
        assert!(report.connected.is_some(), "{report:?}");
        assert!(report.latency_ms.is_some());
        assert_eq!(report.addresses.len(), 1);
        accept.join().expect("the acceptor finishes");
    }

    #[test]
    fn a_refused_port_is_data_not_an_error() {
        let port = {
            let listener = TcpListener::bind("127.0.0.1:0").expect("a listener");
            listener.local_addr().expect("the port").port()
        };

        let report = net_test("127.0.0.1", port, Duration::from_secs(2)).expect("a test runs");
        assert!(report.connected.is_none(), "{report:?}");
        assert!(report.error.is_some(), "a failure names its reason");
    }

    #[test]
    fn a_name_that_does_not_resolve_is_an_error() {
        assert!(matches!(
            net_test("summrise.invalid", 80, Duration::from_secs(1)),
            Err(SystemError::Unresolved(_))
        ));
        assert!(matches!(
            net_test("", 80, Duration::from_secs(1)),
            Err(SystemError::BadHost(_))
        ));
    }

    /// A long-lived process whose executable name is unique to this test, so a kill by name can only
    /// reach the fixture. A shared name is not safe here: the runs timeout tests and the terminal
    /// tests also have `sleep` processes, and a by-name kill of `sleep` once killed those mid-run —
    /// the CI flake where a five-second sleep died with no exit code and `timed_out: false`.
    fn long_child(tag: &str) -> (std::process::Child, String, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("summrise-kill-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("the fixture dir");
        #[cfg(unix)]
        let (binary, name) = {
            let source = ["/bin/sleep", "/usr/bin/sleep"]
                .into_iter()
                .find(|path| std::path::Path::new(path).exists())
                .expect("sleep is installed");
            // `/proc/<pid>/stat`'s comm field is at most 15 bytes; "smk" + pid + tag stays inside it.
            let name = format!("smk{}{tag}", std::process::id());
            let binary = dir.join(&name);
            std::fs::copy(source, &binary).expect("sleep is copied under a unique name");
            (binary, name)
        };
        #[cfg(windows)]
        let (binary, name) = {
            let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
            let source = std::path::Path::new(&root)
                .join("System32")
                .join("ping.exe");
            let name = format!("smk{}{tag}.exe", std::process::id());
            let binary = dir.join(&name);
            std::fs::copy(&source, &binary).expect("ping is copied under a unique name");
            (binary, name)
        };
        #[cfg(unix)]
        let args: &[&str] = &["30"];
        #[cfg(windows)]
        let args: &[&str] = &["-n", "30", "127.0.0.1"];
        let child = spawn_fixture(&binary, args).expect("the fixture starts");
        (child, name, dir)
    }

    /// Spawn the copied fixture, retrying the transient busy error until a deadline. `fs::copy`
    /// has closed the destination by the time this runs, but a sibling test thread that forks
    /// while the copy is still writing inherits the copy's write descriptor; until that child
    /// execs and the descriptor closes (`O_CLOEXEC`), the kernel refuses to exec the file
    /// ("Text file busy", ETXTBSY). Under the full parallel suite that child can be descheduled
    /// inside the window, and the spawn fails even though the copy is complete; a single run has
    /// no sibling forks and never sees it. The holders always exec imminently, so retrying the
    /// spawn of the already-copied file is enough, and a fixture that genuinely cannot start
    /// still fails with its original error once the deadline passes.
    fn spawn_fixture(
        binary: &std::path::Path,
        args: &[&str],
    ) -> std::io::Result<std::process::Child> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match Command::new(binary)
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(child) => return Ok(child),
                Err(error) if spawn_file_busy(&error) && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Whether `error` is the transient refusal to exec a file that is still open for writing:
    /// `ETXTBSY` (26) on Unix, access-denied/sharing-violation on Windows.
    #[cfg(unix)]
    fn spawn_file_busy(error: &std::io::Error) -> bool {
        error.raw_os_error() == Some(26)
    }

    #[cfg(windows)]
    fn spawn_file_busy(error: &std::io::Error) -> bool {
        matches!(error.raw_os_error(), Some(5 | 32))
    }

    #[cfg(not(any(unix, windows)))]
    fn spawn_file_busy(_error: &std::io::Error) -> bool {
        false
    }

    /// Wait for a child that was signalled to leave the table, so the test does not leak it.
    fn wait_until_gone(child: &mut std::process::Child) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = child.kill();
        panic!("a killed child did not exit");
    }
}

// ---------------------------------------------------------------------------------------------
// The declaration's implementation: the device side of `summrise_core::capabilities::system`.
// ---------------------------------------------------------------------------------------------

use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::mcp::{parse, ToolError};
use summrise_core::capabilities::system::{CAPABILITY, DEFAULT_NET_TIMEOUT_MS};

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    CAPABILITY.tools.iter().map(|tool| tool.name)
}

/// Run one of this capability's tools. The work is the machine's; there is no state to pass.
pub async fn call(tool: &str, arguments: Map<String, Value>) -> Result<String, ToolError> {
    match tool {
        "system.process_list" => {
            let arguments: ProcessListArgs = parse(arguments, tool)?;
            let found =
                processes(arguments.name.as_deref()).map_err(|error| refused(tool, error))?;
            let found: Vec<Value> = found
                .iter()
                .map(|process| {
                    json!({
                        "pid": process.pid,
                        "name": process.name,
                        "memory_kb": process.memory_kb,
                    })
                })
                .collect();
            Ok(Value::Array(found).to_string())
        }
        "system.process_kill" => {
            let arguments: ProcessKillArgs = parse(arguments, tool)?;
            let report = kill(arguments.pid, arguments.name.as_deref())
                .map_err(|error| refused(tool, error))?;
            let failed: Vec<Value> = report
                .failed
                .iter()
                .map(|(pid, reason)| json!({ "pid": pid, "reason": reason }))
                .collect();
            Ok(json!({ "killed": report.killed, "failed": failed }).to_string())
        }
        "system.net_test" => {
            let arguments: NetTestArgs = parse(arguments, tool)?;
            let timeout = Duration::from_millis(
                arguments
                    .timeout_ms
                    .unwrap_or(DEFAULT_NET_TIMEOUT_MS)
                    .clamp(1, MAX_TIMEOUT_MS),
            );
            // **THE RESOLVER IS A BLOCKING CALL AND THIS IS A REACTOR THREAD.** A name the DNS
            // server never answers would park a Tokio worker before the connect timeout even
            // starts. The work moves to the blocking pool, where parking costs nothing.
            let (host, port) = (arguments.host.clone(), arguments.port);
            let report = tokio::task::spawn_blocking(move || net_test(&host, port, timeout))
                .await
                .map_err(|_| refused(tool, SystemError::Unresolved(arguments.host.clone())))?
                .map_err(|error| refused(tool, error))?;
            Ok(json!({
                "addresses": report.addresses,
                "connected": report.connected,
                "latency_ms": report.latency_ms,
                "error": report.error,
            })
            .to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the system capability does not declare this tool"
        ))),
    }
}

fn refused(tool: &str, error: impl std::fmt::Display) -> ToolError {
    ToolError::Refused(format!("{tool}: {error}"))
}

/// The arguments `system.process_list` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProcessListArgs {
    name: Option<String>,
}

/// The arguments `system.process_kill` takes: one target, a pid or a name.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProcessKillArgs {
    pid: Option<u32>,
    name: Option<String>,
}

/// The arguments `system.net_test` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NetTestArgs {
    host: String,
    port: u16,
    timeout_ms: Option<u64>,
}
