//! Rust client for Summrise's per-plugin capability broker.

use std::fmt;
use std::time::Duration;

use serde_json::Value;

mod broker;
use broker::{exchange_stream, Field, WireRequest, WireResponse};

const MAX_CALL_TOKEN_BYTES: usize = 512;
const MAX_ARGV: usize = 128;
const MAX_ARG_BYTES: usize = 4096;

fn deadline_for(timeout_ms: u64) -> Duration {
    Duration::from_millis(timeout_ms.saturating_add(10_000)).min(Duration::from_secs(70))
}

async fn run_with_deadline<F>(future: F, deadline: Duration) -> Result<F::Output, SdkError>
where
    F: std::future::Future,
{
    tokio::time::timeout(deadline, future)
        .await
        .map_err(|_| SdkError::Timeout)
}

#[derive(Clone, Debug)]
pub struct SshExecRequest {
    pub tool_name: String,
    pub profile: String,
    pub argv: Vec<String>,
    pub timeout_ms: u64,
    pub max_output_bytes: usize,
}

#[derive(Clone, Debug)]
pub struct SshExecResponse {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u128,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

#[derive(Debug)]
pub enum SdkError {
    MissingEnv,
    InvalidCallToken,
    InvalidRequest,
    Io,
    Protocol,
    Timeout,
    Refused(String),
}

impl fmt::Display for SdkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingEnv => formatter.write_str("the plugin broker environment is missing"),
            Self::InvalidCallToken => {
                formatter.write_str("the MCP call token is missing or invalid")
            }
            Self::InvalidRequest => formatter.write_str("the capability request is invalid"),
            Self::Io => formatter.write_str("the plugin broker channel failed"),
            Self::Protocol => formatter.write_str("the plugin broker response was invalid"),
            Self::Timeout => formatter.write_str("the plugin broker call timed out"),
            Self::Refused(message) => {
                write!(formatter, "the plugin broker refused the call: {message}")
            }
        }
    }
}

impl std::error::Error for SdkError {}

#[derive(Clone)]
pub struct PluginSdk {
    endpoint: String,
    broker_token: String,
}

impl fmt::Debug for PluginSdk {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PluginSdk")
            .field("endpoint", &"<redacted>")
            .field("broker_token", &"<redacted>")
            .finish()
    }
}

impl PluginSdk {
    pub fn new(endpoint: String, broker_token: String) -> Self {
        Self {
            endpoint,
            broker_token,
        }
    }

    pub fn from_env() -> Result<Self, SdkError> {
        let endpoint = std::env::var("SUMMRISE_PLUGIN_BROKER_ENDPOINT")
            .ok()
            .filter(|value| !value.is_empty())
            .ok_or(SdkError::MissingEnv)?;
        let broker_token = std::env::var("SUMMRISE_PLUGIN_BROKER_TOKEN")
            .ok()
            .filter(|value| !value.is_empty())
            .ok_or(SdkError::MissingEnv)?;
        Ok(Self::new(endpoint, broker_token))
    }

    pub async fn ssh_exec(
        &self,
        call_token: &str,
        request: SshExecRequest,
    ) -> Result<SshExecResponse, SdkError> {
        validate_call_token(call_token)?;
        validate_request(&request)?;
        let wire = WireRequest {
            kind: "ssh.exec",
            broker_token: self.broker_token.clone(),
            tool_name: request.tool_name,
            profile: request.profile,
            argv: request.argv,
            timeout_ms: request.timeout_ms,
            max_output_bytes: request.max_output_bytes,
            call_token: call_token.to_owned(),
        };
        let deadline = deadline_for(wire.timeout_ms);
        let response = run_with_deadline(self.exchange(&wire), deadline).await??;
        if response.ok {
            if response.kind != "exec" || !matches!(response.message, Field::Absent) {
                return Err(SdkError::Protocol);
            }
            let exit_code = match response.exit_code {
                Field::Value(code) => code,
                Field::Null => None,
                Field::Absent => return Err(SdkError::Protocol),
            };
            let Field::Value(stdout) = response.stdout else {
                return Err(SdkError::Protocol);
            };
            let Field::Value(stderr) = response.stderr else {
                return Err(SdkError::Protocol);
            };
            let Field::Value(duration_ms) = response.duration_ms else {
                return Err(SdkError::Protocol);
            };
            let Field::Value(stdout_truncated) = response.stdout_truncated else {
                return Err(SdkError::Protocol);
            };
            let Field::Value(stderr_truncated) = response.stderr_truncated else {
                return Err(SdkError::Protocol);
            };
            Ok(SshExecResponse {
                exit_code,
                stdout,
                stderr,
                duration_ms,
                stdout_truncated,
                stderr_truncated,
            })
        } else {
            if response.kind != "refused"
                || !matches!(response.exit_code, Field::Absent)
                || !matches!(response.stdout, Field::Absent)
                || !matches!(response.stderr, Field::Absent)
                || !matches!(response.duration_ms, Field::Absent)
                || !matches!(response.stdout_truncated, Field::Absent)
                || !matches!(response.stderr_truncated, Field::Absent)
            {
                return Err(SdkError::Protocol);
            }
            let Field::Value(message) = response.message else {
                return Err(SdkError::Protocol);
            };
            Err(SdkError::Refused(self.safe_refusal(&message, call_token)))
        }
    }

    async fn exchange(&self, request: &WireRequest) -> Result<WireResponse, SdkError> {
        #[cfg(unix)]
        {
            let stream = tokio::net::UnixStream::connect(&self.endpoint)
                .await
                .map_err(|_| SdkError::Io)?;
            exchange_stream(stream, request).await
        }
        #[cfg(windows)]
        {
            use tokio::net::windows::named_pipe::ClientOptions;

            let stream = ClientOptions::new()
                .open(&self.endpoint)
                .map_err(|_| SdkError::Io)?;
            exchange_stream(stream, request).await
        }
    }

    fn safe_refusal(&self, message: &str, call_token: &str) -> String {
        let mut safe: String = message.chars().take(256).collect();
        for secret in [
            self.endpoint.as_str(),
            self.broker_token.as_str(),
            call_token,
        ] {
            if !secret.is_empty() {
                safe = safe.replace(secret, "[REDACTED]");
            }
        }
        safe
    }
}

pub fn call_token_from_meta(meta: &Value) -> Result<&str, SdkError> {
    meta.get("summrise_call")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty() && token.len() <= MAX_CALL_TOKEN_BYTES)
        .ok_or(SdkError::InvalidCallToken)
}

fn validate_call_token(token: &str) -> Result<(), SdkError> {
    if token.is_empty() || token.len() > MAX_CALL_TOKEN_BYTES || token.chars().any(char::is_control)
    {
        Err(SdkError::InvalidCallToken)
    } else {
        Ok(())
    }
}

fn validate_request(request: &SshExecRequest) -> Result<(), SdkError> {
    if request.tool_name.is_empty()
        || request.tool_name.len() > 128
        || request.tool_name.chars().any(char::is_control)
        || request.profile.is_empty()
        || request.profile.len() > 128
        || request.profile.chars().any(char::is_control)
        || request.argv.is_empty()
        || request.argv.len() > MAX_ARGV
        || request.argv.iter().any(|argument| {
            argument.is_empty()
                || argument.len() > MAX_ARG_BYTES
                || argument.chars().any(char::is_control)
        })
        || request.timeout_ms == 0
        || request.timeout_ms > 60_000
        || request.max_output_bytes == 0
        || request.max_output_bytes > 256 * 1024
    {
        Err(SdkError::InvalidRequest)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::broker::WireResponse;
    use super::{deadline_for, run_with_deadline, PluginSdk, SdkError};

    #[test]
    fn success_wire_response_parses() {
        let response = serde_json::from_str::<WireResponse>(
            r#"{"ok":true,"kind":"exec","exit_code":0,"stdout":"ok","stderr":"","duration_ms":3,"stdout_truncated":false,"stderr_truncated":false}"#,
        )
        .expect("the documented success shape parses");
        assert!(response.ok);
    }

    #[test]
    fn debug_output_redacts_endpoint_and_token() {
        let sdk = PluginSdk::new("endpoint-secret".to_owned(), "token-secret".to_owned());
        let debug = format!("{sdk:?}");
        assert!(!debug.contains("endpoint-secret"), "{debug}");
        assert!(!debug.contains("token-secret"), "{debug}");
    }

    #[tokio::test]
    async fn a_stalled_exchange_times_out_through_the_real_wrapper() {
        let error = run_with_deadline(std::future::pending::<()>(), Duration::from_millis(5))
            .await
            .expect_err("a stalled exchange must time out");
        assert!(matches!(error, SdkError::Timeout));
    }

    #[test]
    fn deadline_is_bounded_from_the_requested_remote_timeout() {
        assert_eq!(deadline_for(1), Duration::from_millis(10_001));
        assert_eq!(deadline_for(60_000), Duration::from_secs(70));
        assert_eq!(deadline_for(90_000), Duration::from_secs(70));
    }
}
