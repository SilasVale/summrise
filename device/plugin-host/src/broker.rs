use std::collections::HashMap;
use std::fmt;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, BufWriter,
};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};

use crate::ssh_exec::ExecLimits;
use crate::ssh_profiles::{SshCommandClass, SshProfileStore};

pub use crate::ssh_exec::SshExecutor;

const MAX_TIMEOUT_MS: u64 = 60_000;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_REQUEST_BYTES: usize = 512 * 1024;
const FRAME_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONNECTIONS: usize = 32;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshExecRequest {
    pub broker_token: String,
    pub tool_name: String,
    pub profile: String,
    pub argv: Vec<String>,
    pub timeout_ms: u64,
    pub max_output_bytes: usize,
    pub call_token: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum BrokerRequest {
    #[serde(rename = "ssh.exec")]
    SshExec(SshExecRequest),
}

#[derive(Serialize)]
#[serde(deny_unknown_fields)]
pub struct SshExecResponse {
    pub ok: bool,
    pub kind: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u128,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

#[derive(Serialize)]
#[serde(deny_unknown_fields)]
pub struct SafeBrokerError {
    pub ok: bool,
    pub kind: String,
    pub message: String,
}

impl SafeBrokerError {
    fn new(message: &str) -> Self {
        Self {
            ok: false,
            kind: "refused".to_owned(),
            message: message.to_owned(),
        }
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum BrokerResponse {
    Ok(SshExecResponse),
    Refused(SafeBrokerError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditCommandClass {
    ReadOnly,
    Destructive,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditOutcome {
    Success,
    Refused,
    Failed,
}

/// The only broker audit projection: no argv, host, key path, environment, tool name, or token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BrokerAudit {
    pub plugin_id: String,
    pub profile_id: Option<String>,
    pub command_class: AuditCommandClass,
    pub outcome: AuditOutcome,
    pub duration_ms: u128,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

pub trait AuditSink: Send + Sync {
    fn record(&self, audit: BrokerAudit);
}

#[derive(Clone, Debug)]
pub struct CallContext {
    pub tool_name: String,
    pub destructive: bool,
}

struct CallToken {
    plugin_id: String,
    context: CallContext,
    expires_at: Instant,
}

#[derive(Default)]
pub struct CallTokenRegistry {
    inner: Mutex<HashMap<String, CallToken>>,
}

pub fn new_broker_token() -> String {
    let mut bytes = [0_u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

impl CallTokenRegistry {
    pub fn issue(
        &self,
        plugin_id: &str,
        tool_name: &str,
        destructive: bool,
        ttl: Duration,
    ) -> String {
        let token = new_broker_token();
        let mut tokens = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let now = Instant::now();
        tokens.retain(|_, record| record.expires_at > now);
        tokens.insert(
            token.clone(),
            CallToken {
                plugin_id: plugin_id.to_owned(),
                context: CallContext {
                    tool_name: tool_name.to_owned(),
                    destructive,
                },
                expires_at: now + ttl,
            },
        );
        token
    }

    pub fn consume(&self, token: &str, plugin_id: &str) -> Option<CallContext> {
        let mut tokens = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let record = tokens.get(token)?;
        if record.plugin_id != plugin_id || record.expires_at <= Instant::now() {
            return None;
        }
        let context = record.context.clone();
        tokens.remove(token);
        Some(context)
    }
}

pub struct BrokerServer {
    plugin_id: String,
    broker_token: String,
    registry: Arc<CallTokenRegistry>,
    profiles: Arc<SshProfileStore>,
    executor: Arc<dyn SshExecutor>,
    connection_slots: Arc<Semaphore>,
    audit: Option<Arc<dyn AuditSink>>,
}

impl BrokerServer {
    pub fn new(
        plugin_id: String,
        broker_token: String,
        registry: Arc<CallTokenRegistry>,
        profiles: Arc<SshProfileStore>,
        executor: Arc<dyn SshExecutor>,
    ) -> Self {
        Self {
            plugin_id,
            broker_token,
            registry,
            profiles,
            executor,
            connection_slots: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            audit: None,
        }
    }

    pub fn with_audit(mut self, audit: Arc<dyn AuditSink>) -> Self {
        self.audit = Some(audit);
        self
    }

    async fn handle(&self, request: BrokerRequest) -> BrokerResponse {
        let mut guard = AuditGuard {
            server: self,
            started: Instant::now(),
            audit: BrokerAudit {
                plugin_id: self.plugin_id.clone(),
                profile_id: None,
                command_class: AuditCommandClass::Unknown,
                outcome: AuditOutcome::Refused,
                duration_ms: 0,
                stdout_truncated: false,
                stderr_truncated: false,
            },
        };
        self.handle_inner(request, &mut guard.audit).await
    }

    async fn handle_inner(
        &self,
        request: BrokerRequest,
        audit: &mut BrokerAudit,
    ) -> BrokerResponse {
        let BrokerRequest::SshExec(request) = request;
        if !constant_time_eq(&request.broker_token, &self.broker_token) {
            return refused("the broker token was refused");
        }
        if request.timeout_ms == 0
            || request.timeout_ms > MAX_TIMEOUT_MS
            || request.max_output_bytes == 0
            || request.max_output_bytes > MAX_OUTPUT_BYTES
        {
            return refused("the requested execution limits were refused");
        }
        let Some(context) = self.registry.consume(&request.call_token, &self.plugin_id) else {
            return refused("the call token was refused");
        };
        if request.tool_name != context.tool_name {
            return refused("the call token was refused");
        }
        let class = match self.profiles.authorize(
            &request.profile,
            &self.plugin_id,
            &request.argv,
            context.destructive,
        ) {
            Ok(class) => class,
            Err(_) => return refused("the SSH profile grant was refused"),
        };
        if class == SshCommandClass::Destructive && !context.destructive {
            return refused("destructive consent is required");
        }
        let Some(profile) = self.profiles.profile(&request.profile) else {
            return refused("the SSH profile was refused");
        };
        audit.profile_id = Some(profile.id.clone());
        audit.command_class = match class {
            SshCommandClass::ReadOnly => AuditCommandClass::ReadOnly,
            SshCommandClass::Destructive => AuditCommandClass::Destructive,
        };
        audit.outcome = AuditOutcome::Failed;
        let limits = ExecLimits {
            timeout: Duration::from_millis(request.timeout_ms),
            max_stdout: request.max_output_bytes,
            max_stderr: request.max_output_bytes,
        };
        match self.executor.exec(profile, &request.argv, limits).await {
            Ok(outcome) => {
                audit.outcome = AuditOutcome::Success;
                audit.duration_ms = outcome.duration_ms;
                audit.stdout_truncated = outcome.stdout_truncated;
                audit.stderr_truncated = outcome.stderr_truncated;
                BrokerResponse::Ok(SshExecResponse {
                    ok: true,
                    kind: "exec".to_owned(),
                    exit_code: outcome.exit_code,
                    stdout: outcome.stdout,
                    stderr: outcome.stderr,
                    duration_ms: outcome.duration_ms,
                    stdout_truncated: outcome.stdout_truncated,
                    stderr_truncated: outcome.stderr_truncated,
                })
            }
            Err(_) => refused("the SSH command failed"),
        }
    }

    pub async fn bind(
        endpoint: String,
        plugin_id: String,
        broker_token: String,
        registry: Arc<CallTokenRegistry>,
        profiles: Arc<SshProfileStore>,
        executor: Arc<dyn SshExecutor>,
    ) -> Result<BrokerHandle, BrokerBindError> {
        Self::bind_with_audit(
            endpoint,
            plugin_id,
            broker_token,
            registry,
            profiles,
            executor,
            None,
        )
        .await
    }

    pub async fn bind_with_audit(
        endpoint: String,
        plugin_id: String,
        broker_token: String,
        registry: Arc<CallTokenRegistry>,
        profiles: Arc<SshProfileStore>,
        executor: Arc<dyn SshExecutor>,
        audit: Option<Arc<dyn AuditSink>>,
    ) -> Result<BrokerHandle, BrokerBindError> {
        let mut server = Self::new(plugin_id, broker_token, registry, profiles, executor);
        if let Some(audit) = audit {
            server = server.with_audit(audit);
        }
        let server = Arc::new(server);
        #[cfg(unix)]
        let task = {
            let listener = tokio::net::UnixListener::bind(&endpoint)
                .map_err(|error| BrokerBindError::new(&endpoint, error))?;
            tokio::spawn(async move {
                let mut connections = JoinSet::new();
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        break;
                    };
                    let server = Arc::clone(&server);
                    let Ok(permit) = server.connection_slots.clone().acquire_owned().await else {
                        break;
                    };
                    connections.spawn(async move {
                        let _permit = permit;
                        let _ = serve_stream(stream, server, FRAME_TIMEOUT).await;
                    });
                    while connections.try_join_next().is_some() {}
                }
            })
        };
        #[cfg(windows)]
        let task = {
            use tokio::net::windows::named_pipe::ServerOptions;

            let first = ServerOptions::new()
                .first_pipe_instance(true)
                .create(&endpoint)
                .map_err(|error| BrokerBindError::new(&endpoint, error))?;
            // The spawned listener re-creates pipe instances for the life of the broker, so it
            // owns its own copy of the endpoint; the handle returned below keeps the original.
            let listener_endpoint = endpoint.clone();
            tokio::spawn(async move {
                let mut pipe = first;
                let mut connections = JoinSet::new();
                loop {
                    if pipe.connect().await.is_err() {
                        break;
                    }
                    let instance = pipe;
                    let next = match ServerOptions::new().create(&listener_endpoint) {
                        Ok(pipe) => pipe,
                        Err(_) => break,
                    };
                    let server = Arc::clone(&server);
                    let Ok(permit) = server.connection_slots.clone().acquire_owned().await else {
                        break;
                    };
                    connections.spawn(async move {
                        let _permit = permit;
                        let _ = serve_stream(instance, server, FRAME_TIMEOUT).await;
                    });
                    while connections.try_join_next().is_some() {}
                    pipe = next;
                }
            })
        };
        Ok(BrokerHandle {
            endpoint,
            task: Arc::new(task),
        })
    }
}

struct AuditGuard<'a> {
    server: &'a BrokerServer,
    started: Instant,
    audit: BrokerAudit,
}

impl Drop for AuditGuard<'_> {
    fn drop(&mut self) {
        if self.audit.duration_ms == 0 {
            self.audit.duration_ms = self.started.elapsed().as_millis();
        }
        if let Some(sink) = &self.server.audit {
            sink.record(self.audit.clone());
        }
    }
}

pub struct BrokerHandle {
    endpoint: String,
    task: Arc<JoinHandle<()>>,
}

impl BrokerHandle {
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn stop(&self) {
        self.task.abort();
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.endpoint);
    }
}

impl Drop for BrokerHandle {
    fn drop(&mut self) {
        self.task.abort();
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.endpoint);
    }
}

/// The broker's listening endpoint could not be created, with the endpoint and the OS reason kept:
/// "could not bind" alone hides the actionable cases (a socket path over `sun_path`, a stale file).
#[derive(Debug)]
pub struct BrokerBindError {
    endpoint: String,
    source: io::Error,
}

impl BrokerBindError {
    fn new(endpoint: &str, source: io::Error) -> Self {
        Self {
            endpoint: endpoint.to_owned(),
            source,
        }
    }
}

impl fmt::Display for BrokerBindError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the plugin capability broker could not bind {}: {}",
            self.endpoint, self.source
        )
    }
}

impl std::error::Error for BrokerBindError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

fn refused(message: &str) -> BrokerResponse {
    BrokerResponse::Refused(SafeBrokerError::new(message))
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    left.as_bytes().ct_eq(right.as_bytes()).into()
}

async fn serve_stream<S>(
    stream: S,
    server: Arc<BrokerServer>,
    frame_timeout: Duration,
) -> std::io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (read, write) = tokio::io::split(stream);
    let mut reader = BufReader::new(read);
    let mut writer = BufWriter::new(write);
    let mut line = String::new();
    let read = tokio::time::timeout(frame_timeout, async {
        (&mut reader)
            .take((MAX_REQUEST_BYTES + 1) as u64)
            .read_line(&mut line)
            .await
    })
    .await;
    let read = match read {
        Ok(Ok(read)) => read,
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::InvalidData => {
            write_response(&mut writer, &refused("the broker request was refused")).await?;
            return Ok(());
        }
        Ok(Err(error)) => return Err(error),
        Err(_) => {
            write_response(&mut writer, &refused("the broker request was refused")).await?;
            return Ok(());
        }
    };
    if read == 0 || line.len() > MAX_REQUEST_BYTES {
        write_response(&mut writer, &refused("the broker request was refused")).await?;
        return Ok(());
    }
    let response = match serde_json::from_str::<BrokerRequest>(&line) {
        Ok(request) => server.handle(request).await,
        Err(_) => refused("the broker request was refused"),
    };
    write_response(&mut writer, &response).await
}

async fn write_response<W>(writer: &mut W, response: &BrokerResponse) -> std::io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    let bytes = serde_json::to_vec(response).map_err(std::io::Error::other)?;
    writer.write_all(&bytes).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use serde_json::json;

    use super::{
        AuditCommandClass, AuditOutcome, AuditSink, BrokerAudit, BrokerRequest, BrokerResponse,
        BrokerServer, CallTokenRegistry, ExecLimits, SafeBrokerError, SshExecRequest, SshExecutor,
        MAX_REQUEST_BYTES,
    };
    use crate::ssh_exec::{ExecError, ExecOutcome};
    use crate::ssh_profiles::{SshProfile, SshProfileStore};
    use crate::test_support::TempDir;

    const PLUGIN: &str = "com.summrise.kiln";
    const BROKER_TOKEN: &str = "broker-secret";
    const KILN: &str = "/home/zhengsaisi/.local/bin/kiln";

    struct FakeExecutor {
        calls: AtomicUsize,
        last_limits: Mutex<Option<ExecLimits>>,
    }

    impl FakeExecutor {
        fn new() -> Self {
            Self {
                calls: AtomicUsize::new(0),
                last_limits: Mutex::new(None),
            }
        }
    }

    #[async_trait]
    impl SshExecutor for FakeExecutor {
        async fn exec(
            &self,
            _profile: &SshProfile,
            _argv: &[String],
            limits: ExecLimits,
        ) -> Result<ExecOutcome, ExecError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            *self.last_limits.lock().unwrap() = Some(limits);
            Ok(ExecOutcome {
                exit_code: Some(0),
                stdout: "ok".to_owned(),
                stderr: String::new(),
                duration_ms: 1,
                stdout_truncated: false,
                stderr_truncated: false,
            })
        }
    }

    fn store() -> Arc<SshProfileStore> {
        let temp = TempDir::new("broker-profiles");
        let path = temp.join("ssh-profiles.json");
        let document = json!({
            "version": 1,
            "profiles": [{
                "id": "work-build",
                "host": "10.10.61.83",
                "port": 22122,
                "user": "zhengsaisi",
                "key_path": "/home/operator/.ssh/work-build",
                "host_key": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "grants": [{
                    "plugin_id": PLUGIN,
                    "allowed_executables": [KILN],
                    "read_only_prefixes": [[KILN, "--json", "projects", "list"]],
                    "destructive_prefixes": [[KILN, "--json", "build", "start"]]
                }]
            }]
        });
        std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        #[cfg(windows)]
        summrise_winsec::protect_file(&path).unwrap();
        Arc::new(SshProfileStore::load(&path).unwrap())
    }

    fn server() -> (BrokerServer, Arc<CallTokenRegistry>, Arc<FakeExecutor>) {
        let registry = Arc::new(CallTokenRegistry::default());
        let executor = Arc::new(FakeExecutor::new());
        let server = BrokerServer::new(
            PLUGIN.to_owned(),
            BROKER_TOKEN.to_owned(),
            Arc::clone(&registry),
            store(),
            executor.clone(),
        );
        (server, registry, executor)
    }

    fn request(call_token: String, argv: &[&str]) -> BrokerRequest {
        BrokerRequest::SshExec(SshExecRequest {
            broker_token: BROKER_TOKEN.to_owned(),
            tool_name: if argv == destructive_argv() {
                "kiln.build.start".to_owned()
            } else {
                "kiln.projects".to_owned()
            },
            profile: "work-build".to_owned(),
            argv: argv.iter().map(|value| (*value).to_owned()).collect(),
            timeout_ms: 10_000,
            max_output_bytes: 1024,
            call_token,
        })
    }

    fn request_mut(call: &mut BrokerRequest) -> &mut SshExecRequest {
        let BrokerRequest::SshExec(request) = call;
        request
    }

    fn read_argv() -> Vec<&'static str> {
        vec![KILN, "--json", "projects", "list"]
    }

    fn destructive_argv() -> Vec<&'static str> {
        vec![KILN, "--json", "build", "start"]
    }

    #[test]
    fn call_tokens_are_single_use_and_bound_to_the_plugin() {
        let registry = CallTokenRegistry::default();
        let token = registry.issue(PLUGIN, "kiln.projects", false, Duration::from_secs(10));
        assert!(registry.consume(&token, "com.example.other").is_none());
        let context = registry
            .consume(&token, PLUGIN)
            .expect("the right plugin may consume it");
        assert_eq!(context.tool_name, "kiln.projects");
        assert!(!context.destructive);
        assert!(registry.consume(&token, PLUGIN).is_none());
    }

    #[test]
    fn expired_call_tokens_are_refused() {
        let registry = CallTokenRegistry::default();
        let token = registry.issue(PLUGIN, "kiln.projects", false, Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(5));
        assert!(registry.consume(&token, PLUGIN).is_none());
    }

    #[tokio::test]
    async fn a_wrong_broker_token_is_refused_before_execution() {
        let (server, _, executor) = server();
        let mut call = request("unused".to_owned(), &read_argv());
        request_mut(&mut call).broker_token = "wrong-secret".to_owned();
        assert!(matches!(
            server.handle(call).await,
            BrokerResponse::Refused(_)
        ));
        assert_eq!(executor.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_read_only_call_executes_read_only_argv() {
        let (server, registry, executor) = server();
        let token = registry.issue(PLUGIN, "kiln.projects", false, Duration::from_secs(10));
        assert!(matches!(
            server.handle(request(token, &read_argv())).await,
            BrokerResponse::Ok(_)
        ));
        assert_eq!(executor.calls.load(Ordering::SeqCst), 1);
        let limits = executor
            .last_limits
            .lock()
            .unwrap()
            .expect("limits are forwarded");
        assert_eq!(limits.timeout, Duration::from_secs(10));
        assert_eq!(limits.max_stdout, 1024);
        assert_eq!(limits.max_stderr, 1024);
    }

    #[tokio::test]
    async fn the_request_tool_name_must_match_the_call_token() {
        let (server, registry, executor) = server();
        let token = registry.issue(PLUGIN, "kiln.projects", false, Duration::from_secs(10));
        let mut call = request(token, &read_argv());
        request_mut(&mut call).tool_name = "kiln.job.status".to_owned();
        assert!(matches!(
            server.handle(call).await,
            BrokerResponse::Refused(_)
        ));
        assert_eq!(executor.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn destructive_argv_cannot_use_a_read_only_call_token() {
        let (server, registry, executor) = server();
        let token = registry.issue(PLUGIN, "kiln.projects", false, Duration::from_secs(10));
        assert!(matches!(
            server.handle(request(token, &destructive_argv())).await,
            BrokerResponse::Refused(_)
        ));
        assert_eq!(executor.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_destructive_call_token_executes_destructive_argv() {
        let (server, registry, executor) = server();
        let token = registry.issue(PLUGIN, "kiln.build.start", true, Duration::from_secs(10));
        assert!(matches!(
            server.handle(request(token, &destructive_argv())).await,
            BrokerResponse::Ok(_)
        ));
        assert_eq!(executor.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn oversized_limits_are_refused_before_execution() {
        let (server, registry, executor) = server();
        let token = registry.issue(PLUGIN, "kiln.projects", false, Duration::from_secs(10));
        let mut call = request(token, &read_argv());
        let request = request_mut(&mut call);
        request.timeout_ms = 999_999;
        request.max_output_bytes = 999_999;
        assert!(matches!(
            server.handle(call).await,
            BrokerResponse::Refused(_)
        ));
        assert_eq!(executor.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn refusals_do_not_echo_tokens_or_argv() {
        let (server, _, executor) = server();
        let mut call = request("super-secret-call-token".to_owned(), &read_argv());
        let request = request_mut(&mut call);
        request.broker_token = "super-secret-broker-token".to_owned();
        request.argv = vec!["super-secret-argv".to_owned()];
        let response = server.handle(call).await;
        let text = serde_json::to_string(&response).unwrap();
        assert!(!text.contains("super-secret"), "{text}");
        assert_eq!(executor.calls.load(Ordering::SeqCst), 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_transport_round_trips_and_call_tokens_are_single_use() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        use tokio::net::UnixStream;

        let temp = TempDir::new("broker-transport");
        let endpoint = temp.join("broker.sock");
        let registry = Arc::new(CallTokenRegistry::default());
        let executor = Arc::new(FakeExecutor::new());
        let handle = BrokerServer::bind(
            endpoint.display().to_string(),
            PLUGIN.to_owned(),
            BROKER_TOKEN.to_owned(),
            Arc::clone(&registry),
            store(),
            executor.clone(),
        )
        .await
        .expect("the broker socket binds");
        let token = registry.issue(PLUGIN, "kiln.projects", false, Duration::from_secs(10));
        let request = json!({
            "kind": "ssh.exec",
            "broker_token": BROKER_TOKEN,
            "tool_name": "kiln.projects",
            "profile": "work-build",
            "argv": read_argv(),
            "timeout_ms": 10000,
            "max_output_bytes": 1024,
            "call_token": token
        });

        let mut stream = UnixStream::connect(&endpoint).await.unwrap();
        stream
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
        let mut reader = tokio::io::BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let response: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["ok"], true);
        assert_eq!(response["kind"], "exec");
        drop(reader);

        let mut stream = UnixStream::connect(&endpoint).await.unwrap();
        stream
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
        let mut reader = tokio::io::BufReader::new(stream);
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        let response: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(response["kind"], "refused");
        assert_eq!(executor.calls.load(Ordering::SeqCst), 1);
        handle.stop();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn malformed_transport_input_is_a_safe_refusal() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        use tokio::net::UnixStream;

        let temp = TempDir::new("broker-malformed");
        let endpoint = temp.join("broker.sock");
        let registry = Arc::new(CallTokenRegistry::default());
        let executor = Arc::new(FakeExecutor::new());
        let handle = BrokerServer::bind(
            endpoint.display().to_string(),
            PLUGIN.to_owned(),
            BROKER_TOKEN.to_owned(),
            registry,
            store(),
            executor.clone(),
        )
        .await
        .unwrap();
        let mut stream = UnixStream::connect(&endpoint).await.unwrap();
        stream.write_all(b"not-json\n").await.unwrap();
        let mut reader = tokio::io::BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let response: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(response["kind"], "refused");
        assert_eq!(executor.calls.load(Ordering::SeqCst), 0);
        handle.stop();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unknown_request_kind_is_a_safe_refusal() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        use tokio::net::UnixStream;

        let temp = TempDir::new("broker-unknown-kind");
        let endpoint = temp.join("broker.sock");
        let handle = BrokerServer::bind(
            endpoint.display().to_string(),
            PLUGIN.to_owned(),
            BROKER_TOKEN.to_owned(),
            Arc::new(CallTokenRegistry::default()),
            store(),
            Arc::new(FakeExecutor::new()),
        )
        .await
        .unwrap();
        let mut stream = UnixStream::connect(&endpoint).await.unwrap();
        stream
            .write_all(b"{\"kind\":\"files.write\"}\n")
            .await
            .unwrap();
        let mut reader = tokio::io::BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let response: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(response["kind"], "refused");
        handle.stop();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn invalid_utf8_is_a_safe_refusal() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        use tokio::net::UnixStream;

        let temp = TempDir::new("broker-invalid-utf8");
        let endpoint = temp.join("broker.sock");
        let handle = BrokerServer::bind(
            endpoint.display().to_string(),
            PLUGIN.to_owned(),
            BROKER_TOKEN.to_owned(),
            Arc::new(CallTokenRegistry::default()),
            store(),
            Arc::new(FakeExecutor::new()),
        )
        .await
        .unwrap();
        let mut stream = UnixStream::connect(&endpoint).await.unwrap();
        stream.write_all(&[0xff, b'\n']).await.unwrap();
        let mut reader = tokio::io::BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let response: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(response["kind"], "refused");
        handle.stop();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn oversized_frame_is_a_safe_refusal() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        use tokio::net::UnixStream;

        let temp = TempDir::new("broker-oversized-frame");
        let endpoint = temp.join("broker.sock");
        let handle = BrokerServer::bind(
            endpoint.display().to_string(),
            PLUGIN.to_owned(),
            BROKER_TOKEN.to_owned(),
            Arc::new(CallTokenRegistry::default()),
            store(),
            Arc::new(FakeExecutor::new()),
        )
        .await
        .unwrap();
        let mut stream = UnixStream::connect(&endpoint).await.unwrap();
        stream
            .write_all(&vec![b'x'; MAX_REQUEST_BYTES + 1])
            .await
            .unwrap();
        let mut reader = tokio::io::BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let response: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(response["kind"], "refused");
        handle.stop();
    }

    #[tokio::test]
    async fn an_idle_pre_auth_frame_times_out_with_a_refusal() {
        use tokio::io::AsyncBufReadExt;

        let (server, _, _) = server();
        let (mut client, stream) = tokio::io::duplex(1024);
        let peer = tokio::spawn(async move {
            super::serve_stream(stream, Arc::new(server), Duration::from_millis(10)).await
        });
        let mut reader = tokio::io::BufReader::new(&mut client);
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(1), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        let response: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(response["kind"], "refused");
        drop(client);
        peer.await.unwrap().unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stopping_the_broker_aborts_idle_connections() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        use tokio::net::UnixStream;

        let temp = TempDir::new("broker-stop-idle");
        let endpoint = temp.join("broker.sock");
        let handle = BrokerServer::bind(
            endpoint.display().to_string(),
            PLUGIN.to_owned(),
            BROKER_TOKEN.to_owned(),
            Arc::new(CallTokenRegistry::default()),
            store(),
            Arc::new(FakeExecutor::new()),
        )
        .await
        .unwrap();
        let mut stream = UnixStream::connect(&endpoint).await.unwrap();
        stream.write_all(b"{").await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        handle.stop();
        let mut reader = tokio::io::BufReader::new(stream);
        let mut line = String::new();
        let read = tokio::time::timeout(Duration::from_millis(100), reader.read_line(&mut line))
            .await
            .expect("stop closes an idle connection promptly");
        assert!(
            matches!(read, Ok(0))
                || read.is_err_and(|error| error.kind() == std::io::ErrorKind::ConnectionReset),
            "the aborted connection reaches EOF or reset"
        );
    }

    #[tokio::test]
    async fn audit_records_are_safe_and_contain_only_the_approved_shape() {
        #[derive(Default)]
        struct Sink(Mutex<Vec<BrokerAudit>>);
        impl AuditSink for Sink {
            fn record(&self, audit: BrokerAudit) {
                self.0.lock().unwrap().push(audit);
            }
        }

        let sink = Arc::new(Sink::default());
        let registry = Arc::new(CallTokenRegistry::default());
        let executor = Arc::new(FakeExecutor::new());
        let server = BrokerServer::new(
            PLUGIN.to_owned(),
            BROKER_TOKEN.to_owned(),
            Arc::clone(&registry),
            store(),
            executor,
        )
        .with_audit(Arc::clone(&sink) as Arc<dyn AuditSink>);
        let token = registry.issue(PLUGIN, "kiln.projects", false, Duration::from_secs(10));
        let argv = vec![KILN, "--json", "projects", "list", "super-secret-argv"];
        assert!(matches!(
            server.handle(request(token, &argv)).await,
            BrokerResponse::Ok(_)
        ));
        let audit = sink.0.lock().unwrap()[0].clone();
        assert_eq!(audit.plugin_id, PLUGIN);
        assert_eq!(audit.profile_id.as_deref(), Some("work-build"));
        assert_eq!(audit.command_class, AuditCommandClass::ReadOnly);
        assert_eq!(audit.outcome, AuditOutcome::Success);
        assert!(!audit.stdout_truncated);
        assert!(!audit.stderr_truncated);
        let text = serde_json::to_string(&audit).unwrap();
        for secret in [
            "super-secret-argv",
            "10.10.61.83",
            "/home/operator/.ssh",
            BROKER_TOKEN,
        ] {
            assert!(!text.contains(secret), "{secret}: {text}");
        }

        let mut refused = request("super-secret-call-token".to_owned(), &read_argv());
        request_mut(&mut refused).broker_token = "super-secret-broker-token".to_owned();
        assert!(matches!(
            server.handle(refused).await,
            BrokerResponse::Refused(_)
        ));
        let audits = sink.0.lock().unwrap();
        let audit = audits.last().unwrap();
        assert_eq!(audit.profile_id, None);
        assert_eq!(audit.command_class, AuditCommandClass::Unknown);
        assert_eq!(audit.outcome, AuditOutcome::Refused);
        let text = serde_json::to_string(audit).unwrap();
        assert!(!text.contains("super-secret"), "{text}");
    }

    #[test]
    fn safe_broker_errors_have_a_stable_shape() {
        let error = SafeBrokerError::new("the request was refused");
        assert_eq!(error.message, "the request was refused");
    }
}
