//! The launch boundary: how a plugin process is started.
//!
//! Every spawn goes through [`Launcher`], a one-method boundary. Production uses
//! [`ProcessLauncher`] (`tokio::process`); the tests replace it with a scripted peer
//! over `tokio::io::duplex`.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use crate::logs::LogSink;
use crate::session::Session;

/// The child process behind a live session. The supervisor owns it; dropping it kills it.
pub trait ChildProcess: Send + Sync {
    /// Ask the operating system to terminate the child. Best effort: a process already gone is fine.
    fn kill(&self);
}

/// Everything a launcher needs to start one plugin.
pub struct LaunchSpec {
    /// The manifest's argv.
    pub command: Vec<String>,
    /// The resolved working directory.
    pub cwd: PathBuf,
    /// The manifest's environment additions.
    pub env: BTreeMap<String, String>,
    /// The per-plugin capability broker endpoint, when the manifest declares `ssh.exec`.
    pub broker_endpoint: Option<String>,
    /// The per-plugin broker token, when the manifest declares `ssh.exec`.
    pub broker_token: Option<String>,
    /// The plugin id bound into the broker, when it is enabled.
    pub plugin_id: Option<String>,
    /// The manifest's declared capabilities.
    pub capabilities: Vec<String>,
    /// The plugin's log, for the session's protocol notes.
    pub log: LogSink,
}

/// One started plugin: the live protocol session and the process that owns it.
pub struct Launched {
    /// The stdio MCP session over the child's pipes (or a duplex in a test).
    pub session: Session,
    /// The process, killed on stop or when the host is dropped.
    pub child: Arc<dyn ChildProcess>,
    /// The operating system's pid, when it has one.
    pub pid: Option<u32>,
}

/// The one boundary between the supervisor and the operating system.
///
/// Production has one implementation ([`ProcessLauncher`]); a test supplies a scripted peer on
/// `tokio::io::duplex`. Because both return a real [`Session`], the state machine is exercised
/// against the same protocol code that runs on a device.
pub trait Launcher: Send + Sync {
    /// Start one plugin and return its session.
    fn launch(&self, spec: &LaunchSpec) -> Result<Launched, String>;
}

/// The real launcher: a `tokio::process` child speaking MCP on stdin/stdout.
pub struct ProcessLauncher;

impl Launcher for ProcessLauncher {
    fn launch(&self, spec: &LaunchSpec) -> Result<Launched, String> {
        let mut command = tokio::process::Command::new(&spec.command[0]);
        command.args(&spec.command[1..]);
        command.current_dir(&spec.cwd);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // The last line of defence against an orphan: if every handle to the host is dropped — a
        // panic, a test, a shutdown that did not reach `stop_all` — dropping the child kills it.
        command.kill_on_drop(true);
        let env = merged_env(spec);
        if !env.is_empty() {
            command.envs(&env);
        }
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: a plugin is not a console app.

        let mut child = command
            .spawn()
            .map_err(|error| format!("could not run {}: {error}", spec.command[0]))?;
        let pid = child.id();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "the child was started without a stdin pipe".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "the child was started without a stdout pipe".to_owned())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "the child was started without a stderr pipe".to_owned())?;

        let session = Session::new(ChildStdio { stdin, stdout }, spec.log.clone());
        let log = spec.log.clone();
        // stderr is copied to the log; stdout is the protocol and is not logged line by line.
        tokio::spawn(async move {
            use tokio::io::AsyncBufReadExt as _;
            let mut lines = tokio::io::BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                log.line(line);
            }
        });

        Ok(Launched {
            session,
            child: Arc::new(RealChild {
                child: Mutex::new(child),
            }),
            pid,
        })
    }
}

fn merged_env(spec: &LaunchSpec) -> BTreeMap<String, String> {
    let mut env = spec.env.clone();
    if let Some(endpoint) = &spec.broker_endpoint {
        env.insert(
            "SUMMRISE_PLUGIN_BROKER_ENDPOINT".to_owned(),
            endpoint.clone(),
        );
    }
    if let Some(token) = &spec.broker_token {
        env.insert("SUMMRISE_PLUGIN_BROKER_TOKEN".to_owned(), token.clone());
    }
    env
}

/// The real child.
struct RealChild {
    child: Mutex<tokio::process::Child>,
}

impl ChildProcess for RealChild {
    fn kill(&self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.start_kill();
        }
    }
}

/// The two pipes of a child's stdio, joined into the one duplex stream a [`Session`] reads.
struct ChildStdio {
    stdin: tokio::process::ChildStdin,
    stdout: tokio::process::ChildStdout,
}

impl tokio::io::AsyncRead for ChildStdio {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for ChildStdio {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stdin).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stdin).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stdin).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_env_merge_prevents_manifest_broker_override() {
        let spec = LaunchSpec {
            command: vec!["kiln-plugin".to_owned()],
            cwd: PathBuf::from("."),
            env: BTreeMap::from([
                (
                    "SUMMRISE_PLUGIN_BROKER_ENDPOINT".to_owned(),
                    "manifest-endpoint".to_owned(),
                ),
                (
                    "SUMMRISE_PLUGIN_BROKER_TOKEN".to_owned(),
                    "manifest-token".to_owned(),
                ),
            ]),
            broker_endpoint: Some("real-endpoint".to_owned()),
            broker_token: Some("real-token".to_owned()),
            plugin_id: Some("com.example.kiln".to_owned()),
            capabilities: vec!["ssh.exec".to_owned()],
            log: LogSink::to_memory(Arc::new(Mutex::new(Vec::new()))),
        };
        let env = merged_env(&spec);
        assert_eq!(env["SUMMRISE_PLUGIN_BROKER_ENDPOINT"], "real-endpoint");
        assert_eq!(env["SUMMRISE_PLUGIN_BROKER_TOKEN"], "real-token");
    }
}
