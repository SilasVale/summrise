use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use russh::client::{self, Handle, Msg};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg};
use tokio::io::AsyncReadExt;

use crate::ssh_profiles::SshProfile;

const MAX_ARGV: usize = 128;
const MAX_ARG_BYTES: usize = 4096;
const MAX_KEY_BYTES: usize = 1024 * 1024;

/// Bounds for one brokered command.
#[derive(Clone, Copy, Debug)]
pub struct ExecLimits {
    pub timeout: Duration,
    pub max_stdout: usize,
    pub max_stderr: usize,
}

impl Default for ExecLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_stdout: 64 * 1024,
            max_stderr: 16 * 1024,
        }
    }
}

/// The verified result of one remote command.
#[derive(Clone, Debug)]
pub struct ExecOutcome {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u128,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

/// Safe failure classes; no OS/transport text or credential value is carried.
#[derive(Debug)]
pub enum ExecError {
    InvalidArgv,
    Key,
    HostKeyMismatch,
    Connect,
    Authentication,
    Channel,
    Timeout,
}

impl fmt::Display for ExecError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidArgv => "the SSH argv is invalid",
            Self::Key => "the SSH private key was refused",
            Self::HostKeyMismatch => "the SSH host key did not match the configured pin",
            Self::Connect => "the SSH connection failed",
            Self::Authentication => "the SSH credentials were rejected",
            Self::Channel => "the SSH command channel failed",
            Self::Timeout => "the SSH command did not finish before its deadline",
        })
    }
}

impl std::error::Error for ExecError {}

impl From<russh::Error> for ExecError {
    fn from(_: russh::Error) -> Self {
        Self::Connect
    }
}

/// The execution seam the broker consumes in tests and production.
#[async_trait]
pub trait SshExecutor: Send + Sync {
    async fn exec(
        &self,
        profile: &SshProfile,
        argv: &[String],
        limits: ExecLimits,
    ) -> Result<ExecOutcome, ExecError>;
}

/// The production russh executor.
pub struct RusshSshExecutor;

#[async_trait]
impl SshExecutor for RusshSshExecutor {
    async fn exec(
        &self,
        profile: &SshProfile,
        argv: &[String],
        limits: ExecLimits,
    ) -> Result<ExecOutcome, ExecError> {
        validate_argv(argv)?;
        let command = quote_argv(argv)?;
        let started = Instant::now();

        let operation = async {
            let private_key = load_private_key(&profile.key_path).await?;
            let config = Arc::new(client::Config {
                inactivity_timeout: Some(Duration::from_secs(30)),
                keepalive_interval: Some(Duration::from_secs(5)),
                ..Default::default()
            });
            let handler = ClientHandler {
                expected: profile.host_key.clone(),
            };
            let mut handle: Handle<ClientHandler> =
                client::connect(config, (profile.host.as_str(), profile.port), handler)
                    .await
                    .map_err(|error| match error {
                        ExecError::HostKeyMismatch => ExecError::HostKeyMismatch,
                        _ => ExecError::Connect,
                    })?;
            let key = PrivateKeyWithHashAlg::new(Arc::new(private_key), None);
            let authenticated = handle
                .authenticate_publickey(&profile.user, key)
                .await
                .map_err(|_| ExecError::Authentication)?;
            if !authenticated.success() {
                return Err(ExecError::Authentication);
            }
            let channel = handle
                .channel_open_session()
                .await
                .map_err(|_| ExecError::Channel)?;
            channel
                .exec(true, command)
                .await
                .map_err(|_| ExecError::Channel)?;

            let mut peer = RusshChannelPeer { channel };
            let collected = collect_output(&mut peer, limits).await;
            let (stdout, stdout_redaction_truncated) = redact_and_bound(
                &collected.stdout,
                limits.max_stdout,
                &profile.redact_patterns,
            );
            let (stderr, stderr_redaction_truncated) = redact_and_bound(
                &collected.stderr,
                limits.max_stderr,
                &profile.redact_patterns,
            );
            Ok(ExecOutcome {
                exit_code: collected.exit_code,
                stdout,
                stderr,
                duration_ms: started.elapsed().as_millis(),
                stdout_truncated: collected.stdout_truncated || stdout_redaction_truncated,
                stderr_truncated: collected.stderr_truncated || stderr_redaction_truncated,
            })
        };

        run_with_timeout(operation, limits.timeout).await?
    }
}

struct ClientHandler {
    expected: String,
}

impl client::Handler for ClientHandler {
    type Error = ExecError;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // The pin is a bare key fingerprint; a certificate is an identity a CA signed, not the
        // key the pin names. Reading it as its inner key would compare against something the
        // operator never pinned, so certificates are refused until they are a supported feature.
        if key.certificate().is_some() {
            return Err(ExecError::HostKeyMismatch);
        }
        let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        verify_fingerprint(&self.expected, &fingerprint)?;
        Ok(true)
    }
}

#[async_trait]
trait ChannelPeer: Send {
    async fn next(&mut self) -> Option<ChannelMsg>;
}

struct RusshChannelPeer {
    channel: Channel<Msg>,
}

#[async_trait]
impl ChannelPeer for RusshChannelPeer {
    async fn next(&mut self) -> Option<ChannelMsg> {
        self.channel.wait().await
    }
}

#[derive(Debug)]
struct CollectedOutput {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    exit_code: Option<i32>,
    stdout_truncated: bool,
    stderr_truncated: bool,
}

async fn collect_output(peer: &mut dyn ChannelPeer, limits: ExecLimits) -> CollectedOutput {
    let mut output = CollectedOutput {
        stdout: Vec::new(),
        stderr: Vec::new(),
        exit_code: None,
        stdout_truncated: false,
        stderr_truncated: false,
    };
    while let Some(message) = peer.next().await {
        match message {
            ChannelMsg::Data { data } => {
                output.stdout_truncated |=
                    extend_capped(&mut output.stdout, &data, limits.max_stdout);
            }
            ChannelMsg::ExtendedData { data, ext: 1 } => {
                output.stderr_truncated |=
                    extend_capped(&mut output.stderr, &data, limits.max_stderr);
            }
            ChannelMsg::ExitStatus { exit_status } => output.exit_code = Some(exit_status as i32),
            ChannelMsg::ExitSignal { .. } => output.exit_code = None,
            ChannelMsg::Eof | ChannelMsg::Close => break,
            _ => {}
        }
    }
    output
}

async fn run_with_timeout<F>(future: F, timeout: Duration) -> Result<F::Output, ExecError>
where
    F: std::future::Future,
{
    tokio::time::timeout(timeout, future)
        .await
        .map_err(|_| ExecError::Timeout)
}

fn validate_argv(argv: &[String]) -> Result<(), ExecError> {
    if argv.is_empty() || argv.len() > MAX_ARGV {
        return Err(ExecError::InvalidArgv);
    }
    if argv.iter().any(|argument| {
        argument.is_empty()
            || argument.len() > MAX_ARG_BYTES
            || argument.chars().any(char::is_control)
    }) {
        return Err(ExecError::InvalidArgv);
    }
    Ok(())
}

/// SSH exec carries one command string and sshd passes it to the user's shell. Quote every argv
/// element as a POSIX single-quoted word so metacharacters remain data, not syntax.
fn quote_argv(argv: &[String]) -> Result<String, ExecError> {
    validate_argv(argv)?;
    Ok(argv
        .iter()
        .map(|argument| format!("'{}'", argument.replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" "))
}

fn verify_fingerprint(expected: &str, actual: &str) -> Result<(), ExecError> {
    if expected == actual {
        Ok(())
    } else {
        Err(ExecError::HostKeyMismatch)
    }
}

async fn load_private_key(path: &Path) -> Result<PrivateKey, ExecError> {
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|_| ExecError::Key)?;
    let mut bytes = Vec::new();
    file.take((MAX_KEY_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| ExecError::Key)?;
    if bytes.len() > MAX_KEY_BYTES {
        return Err(ExecError::Key);
    }
    let text = String::from_utf8(bytes).map_err(|_| ExecError::Key)?;
    PrivateKey::from_openssh(text.replace("\r\n", "\n")).map_err(|_| ExecError::Key)
}

fn extend_capped(buffer: &mut Vec<u8>, data: &[u8], maximum: usize) -> bool {
    let remaining = maximum.saturating_sub(buffer.len());
    let take = remaining.min(data.len());
    buffer.extend_from_slice(&data[..take]);
    data.len() > take
}

fn redact_and_bound(bytes: &[u8], maximum: usize, patterns: &[String]) -> (String, bool) {
    let raw_truncated = bytes.len() > maximum;
    let text = String::from_utf8_lossy(&bytes[..maximum.min(bytes.len())]).into_owned();
    let mut redacted = redact_text(&text, patterns);
    let redaction_truncated = redacted.len() > maximum;
    if redaction_truncated {
        truncate_utf8(&mut redacted, maximum);
    }
    (redacted, raw_truncated || redaction_truncated)
}

fn redact_text(text: &str, patterns: &[String]) -> String {
    let mut output = String::new();
    let mut private_key = false;
    for line in text.split_inclusive('\n') {
        let lower = line.to_ascii_lowercase();
        let begin = lower.contains("-----begin") && lower.contains("private key-----");
        let end = lower.contains("-----end") && lower.contains("private key-----");
        let credential = lower.contains("authorization:")
            || lower.contains("bearer ")
            || lower.trim_start().starts_with("password=")
            || lower.trim_start().starts_with("token=")
            || lower.trim_start().starts_with("access_token=")
            || lower.trim_start().starts_with("api_key=")
            || lower.trim_start().starts_with("secret=")
            || lower.contains("\"password\"")
            || lower.contains("\"token\"")
            || lower.contains("\"secret\"");
        if begin || private_key || credential {
            output.push_str("[REDACTED]");
            if line.ends_with('\n') {
                output.push('\n');
            }
        } else {
            output.push_str(line);
        }
        if begin {
            private_key = true;
        }
        if end {
            private_key = false;
        }
    }
    redact_literals(&output, patterns)
}

fn redact_literals(text: &str, patterns: &[String]) -> String {
    let mut output = String::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        let matched = patterns
            .iter()
            .filter(|pattern| rest.starts_with(*pattern))
            .max_by_key(|pattern| pattern.len());
        if let Some(pattern) = matched {
            output.push_str("[REDACTED]");
            index += pattern.len();
        } else {
            let character = rest.chars().next().expect("index is inside the string");
            output.push(character);
            index += character.len_utf8();
        }
    }
    output
}

fn truncate_utf8(text: &mut String, maximum: usize) {
    if text.len() <= maximum {
        return;
    }
    let mut end = maximum;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::time::Duration;

    use async_trait::async_trait;
    use russh::client::Handler;
    use russh::keys::ssh_key::PublicKey;
    use russh::keys::PublicKeyOrCertificate;
    use russh::ChannelMsg;

    use super::{
        collect_output, load_private_key, quote_argv, redact_and_bound, run_with_timeout,
        validate_argv, verify_fingerprint, ChannelPeer, ClientHandler, ExecError, ExecLimits,
        RusshSshExecutor, SshExecutor,
    };
    use crate::ssh_profiles::SshProfile;
    use crate::test_support::TempDir;

    fn profile() -> SshProfile {
        SshProfile {
            id: "work-build".to_owned(),
            host: "127.0.0.1".to_owned(),
            port: 1,
            user: "operator".to_owned(),
            key_path: PathBuf::from("/definitely/missing/private-key"),
            host_key: "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned(),
            redact_patterns: vec![],
            grants: vec![],
        }
    }

    #[test]
    fn argv_is_quoted_without_shell_expansion() {
        let argv = vec![
            "/home/operator/bin/kiln".to_owned(),
            "--message".to_owned(),
            "hello world; $(touch /tmp/nope)".to_owned(),
            "it's quoted".to_owned(),
        ];
        assert_eq!(
            quote_argv(&argv).unwrap(),
            "'/home/operator/bin/kiln' '--message' 'hello world; $(touch /tmp/nope)' 'it'\\''s quoted'"
        );
    }

    #[test]
    fn argv_rejects_empty_control_and_oversized_arguments() {
        assert!(validate_argv(&[]).is_err());
        assert!(validate_argv(&["/bin/true".to_owned(), "".to_owned()]).is_err());
        assert!(validate_argv(&["/bin/true".to_owned(), "line\nbreak".to_owned()]).is_err());
        assert!(validate_argv(&["/bin/true".to_owned(), "x".repeat(4097)]).is_err());
    }

    #[test]
    fn host_key_comparison_is_exact_and_errors_do_not_echo_fingerprints() {
        let expected = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        assert!(verify_fingerprint(expected, expected).is_ok());
        let error = verify_fingerprint(
            expected,
            "SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
        )
        .expect_err("a changed host key must be refused");
        assert!(matches!(error, ExecError::HostKeyMismatch));
        let text = error.to_string();
        assert!(!text.contains("AAAA"), "{text}");
        assert!(!text.contains("BBBB"), "{text}");
    }

    #[test]
    fn output_is_bounded_and_credential_shapes_are_redacted() {
        let input = b"Authorization: Bearer super-secret\npassword=hunter2\naccess_token=abc123\n{\"password\":\"json-secret\"}\ncustom-secret\nok\n";
        let (output, truncated) = redact_and_bound(input, 1024, &["custom-secret".to_owned()]);
        assert!(!truncated);
        for secret in [
            "super-secret",
            "hunter2",
            "abc123",
            "json-secret",
            "custom-secret",
        ] {
            assert!(!output.contains(secret), "{secret}: {output}");
        }
        assert!(output.contains("ok"));

        let (output, truncated) = redact_and_bound(b"abcdef", 3, &[]);
        assert_eq!(output, "abc");
        assert!(truncated);
    }

    #[tokio::test]
    async fn invalid_argv_is_refused_before_key_or_network_access() {
        let error = RusshSshExecutor
            .exec(&profile(), &[], ExecLimits::default())
            .await
            .expect_err("empty argv must not reach key loading or connect");
        assert!(matches!(error, ExecError::InvalidArgv));
    }

    struct FakePeer {
        messages: VecDeque<ChannelMsg>,
    }

    #[async_trait]
    impl ChannelPeer for FakePeer {
        async fn next(&mut self) -> Option<ChannelMsg> {
            self.messages.pop_front()
        }
    }

    #[tokio::test]
    async fn channel_collection_caps_streams_and_keeps_exit_status() {
        let mut peer = FakePeer {
            messages: VecDeque::from([
                ChannelMsg::Data {
                    data: Vec::from(b"abcdef").into(),
                },
                ChannelMsg::ExtendedData {
                    data: Vec::from(b"error").into(),
                    ext: 1,
                },
                ChannelMsg::ExitStatus { exit_status: 7 },
                ChannelMsg::Close,
            ]),
        };
        let collected = collect_output(
            &mut peer,
            ExecLimits {
                max_stdout: 3,
                max_stderr: 2,
                ..ExecLimits::default()
            },
        )
        .await;
        assert_eq!(collected.stdout, b"abc");
        assert_eq!(collected.stderr, b"er");
        assert_eq!(collected.exit_code, Some(7));
        assert!(collected.stdout_truncated);
        assert!(collected.stderr_truncated);
    }

    #[tokio::test]
    async fn channel_close_without_exit_status_is_unknown() {
        let mut peer = FakePeer {
            messages: VecDeque::from([ChannelMsg::Close]),
        };
        let collected = collect_output(&mut peer, ExecLimits::default()).await;
        assert_eq!(collected.exit_code, None);
    }

    #[tokio::test]
    async fn timeout_is_a_typed_error() {
        let error = run_with_timeout(std::future::pending::<()>(), Duration::from_millis(5))
            .await
            .expect_err("a pending operation must time out");
        assert!(matches!(error, ExecError::Timeout));
    }

    #[tokio::test]
    async fn host_key_handler_refuses_a_changed_key() {
        let public = PublicKey::from_openssh(
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAID9Di6/++ug0wkh3vufy9H5SXaFZCN05HkxXsiqAwXEn",
        )
        .unwrap();
        let mut handler = ClientHandler {
            expected: "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned(),
        };
        assert!(matches!(
            handler
                .check_server_key(&PublicKeyOrCertificate::from(public))
                .await,
            Err(ExecError::HostKeyMismatch)
        ));
    }

    /// A host certificate is refused, not compared as its inner key: the pin names a key, and a
    /// certificate is a CA's statement about one. Until certificate host keys are supported, the
    /// only safe answer is a refusal.
    ///
    /// MUTATION: read `key.public_key()` unconditionally -> a certificate is judged by its inner
    /// key instead of being refused.
    #[tokio::test]
    async fn host_key_handler_refuses_a_certificate() {
        let certificate = russh::keys::Certificate::from_openssh(CERTIFICATE_HOST_KEY)
            .expect("the fixture certificate parses");
        let mut handler = ClientHandler {
            expected: "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned(),
        };
        assert!(matches!(
            handler
                .check_server_key(&PublicKeyOrCertificate::Certificate(certificate))
                .await,
            Err(ExecError::HostKeyMismatch)
        ));
    }

    /// A host certificate, generated once and embedded: the `ssh-key` crate parses certificates
    /// but has no signing API, so a fixture cannot mint one at test time. It carries a public key
    /// and a CA signature only, never private material.
    const CERTIFICATE_HOST_KEY: &str = "ssh-ed25519-cert-v01@openssh.com AAAAIHNzaC1lZDI1NTE5LWNlcnQtdjAxQG9wZW5zc2guY29tAAAAIK+GjkUwm7Z0cH2OzhBpoW9dx6CU72BNtm4iJaLjO6OJAAAAINm5OHn++/3rSWoSycjRhK7v+00VAESuy+SZ7DV+fodDAAAAAAAAAAAAAAACAAAADXN1bW1yaXNlLXRlc3QAAAANAAAACTEyNy4wLjAuMQAAAABrFkhFAAAAAGz3e8UAAAAAAAAAAAAAAAAAAAAzAAAAC3NzaC1lZDI1NTE5AAAAIMFktZ+nBg4mgoo4dbdmxEbCg2tAJq3Z8lm+3Wgikad0AAAAUwAAAAtzc2gtZWQyNTUxOQAAAECboJstYEIkzRP6WWHxdZ+gjhLUDOKcYNkNbWGVqklDenh2Coh/DA9oJhBYS38xANO5gmqvQAbVxp7p1Fel9i0K zss@zss";

    struct HangingPeer;

    #[async_trait]
    impl ChannelPeer for HangingPeer {
        async fn next(&mut self) -> Option<ChannelMsg> {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn a_hanging_fake_peer_times_out_through_collection() {
        let mut peer = HangingPeer;
        let error = run_with_timeout(
            collect_output(&mut peer, ExecLimits::default()),
            Duration::from_millis(5),
        )
        .await
        .expect_err("a hanging peer must time out");
        assert!(matches!(error, ExecError::Timeout));
    }

    #[tokio::test]
    async fn an_oversized_private_key_is_refused_without_unbounded_read() {
        let temp = TempDir::new("oversized-private-key");
        let path = temp.join("key");
        std::fs::write(&path, vec![b'x'; 1024 * 1024 + 1]).unwrap();
        assert!(matches!(load_private_key(&path).await, Err(ExecError::Key)));
    }

    #[test]
    fn repeated_redaction_patterns_do_not_amplify_the_marker() {
        let patterns = vec!["E".to_owned(); 64];
        let (output, truncated) = redact_and_bound(b"EEE", 1024, &patterns);
        assert!(!truncated);
        assert_eq!(output, "[REDACTED][REDACTED][REDACTED]");
    }

    #[test]
    fn exec_limits_have_safe_defaults() {
        let limits = ExecLimits::default();
        assert_eq!(limits.timeout, Duration::from_secs(30));
        assert_eq!(limits.max_stdout, 64 * 1024);
        assert_eq!(limits.max_stderr, 16 * 1024);
    }
}
