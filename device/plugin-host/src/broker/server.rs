//! The broker's decision half: one authenticated request in, one bounded execution out.
//!
//! [`BrokerServer`] owns the plugin identity, the call-token registry, the SSH profile store and
//! the executor; `handle` is the single place a request is authorised and turned into a response,
//! and `bind` is the only place a listening endpoint is created.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::ssh_exec::ExecLimits;
use crate::ssh_profiles::{SshCommandClass, SshProfileStore};

use super::{
    constant_time_eq, refused, serve_stream, AuditCommandClass, AuditGuard, AuditOutcome,
    AuditSink, BrokerAudit, BrokerBindError, BrokerHandle, BrokerRequest, BrokerResponse,
    CallTokenRegistry, SafeBrokerError, SshExecRequest, SshExecResponse, SshExecutor,
    FRAME_TIMEOUT, MAX_CONNECTIONS, MAX_OUTPUT_BYTES, MAX_TIMEOUT_MS,
};

pub struct BrokerServer {
    plugin_id: String,
    broker_token: String,
    registry: Arc<CallTokenRegistry>,
    profiles: Arc<SshProfileStore>,
    executor: Arc<dyn SshExecutor>,
    connection_slots: Arc<Semaphore>,
    pub(super) audit: Option<Arc<dyn AuditSink>>,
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

    pub(super) async fn handle(&self, request: BrokerRequest) -> BrokerResponse {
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
