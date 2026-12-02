#![cfg(unix)]

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};
use summrise_plugin_sdk::{call_token_from_meta, PluginSdk, SdkError, SshExecRequest};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::net::UnixListener;
use tokio::task::JoinHandle;

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "summrise-plugin-sdk-test-{}-{unique}-{label}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn endpoint(&self) -> String {
        self.0.join("broker.sock").display().to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn request() -> SshExecRequest {
    SshExecRequest {
        tool_name: "kiln.projects".to_owned(),
        profile: "work-build".to_owned(),
        argv: vec![
            "/home/operator/bin/kiln".to_owned(),
            "--json".to_owned(),
            "projects".to_owned(),
            "list".to_owned(),
        ],
        timeout_ms: 10_000,
        max_output_bytes: 1024,
    }
}

async fn fake_broker(endpoint: String, response: Value) -> JoinHandle<Value> {
    let listener = UnixListener::bind(endpoint).unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut reader = tokio::io::BufReader::new(&mut stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        let mut bytes = serde_json::to_vec(&response).unwrap();
        bytes.push(b'\n');
        let _ = stream.write_all(&bytes).await;
        let _ = stream.flush().await;
        request
    })
}

#[tokio::test]
async fn success_request_is_exact_and_response_is_parsed() {
    let temp = TempDir::new("success");
    let expected = json!({
        "kind": "ssh.exec",
        "broker_token": "broker-secret",
        "tool_name": "kiln.projects",
        "profile": "work-build",
        "argv": ["/home/operator/bin/kiln", "--json", "projects", "list"],
        "timeout_ms": 10000,
        "max_output_bytes": 1024,
        "call_token": "call-secret"
    });
    let response = json!({
        "ok": true,
        "kind": "exec",
        "exit_code": 0,
        "stdout": "ok",
        "stderr": "",
        "duration_ms": 3,
        "stdout_truncated": false,
        "stderr_truncated": false
    });
    let peer = fake_broker(temp.endpoint(), response).await;
    let sdk = PluginSdk::new(temp.endpoint(), "broker-secret".to_owned());
    let result = sdk.ssh_exec("call-secret", request()).await;
    let seen = peer.await.unwrap();
    assert_eq!(seen, expected);
    let outcome = result.expect("the broker response is valid");
    assert_eq!(outcome.exit_code, Some(0));
    assert_eq!(outcome.stdout, "ok");
    assert_eq!(outcome.duration_ms, 3);
}

#[tokio::test]
async fn refusal_preserves_safe_text_without_echoing_tokens() {
    let temp = TempDir::new("refusal");
    let response = json!({
        "ok": false,
        "kind": "refused",
        "message": "the request was refused broker-secret call-secret"
    });
    let peer = fake_broker(temp.endpoint(), response).await;
    let sdk = PluginSdk::new(temp.endpoint(), "broker-secret".to_owned());
    let error = sdk
        .ssh_exec("call-secret", request())
        .await
        .expect_err("the broker refused the call");
    let text = error.to_string();
    assert!(text.contains("refused"), "{text}");
    assert!(!text.contains("broker-secret"), "{text}");
    assert!(!text.contains("call-secret"), "{text}");
    peer.await.unwrap();
}

#[tokio::test]
async fn malformed_response_is_a_protocol_error() {
    let temp = TempDir::new("malformed");
    let peer = fake_broker(temp.endpoint(), json!({"ok": true})).await;
    let sdk = PluginSdk::new(temp.endpoint(), "broker-secret".to_owned());
    assert!(matches!(
        sdk.ssh_exec("call-secret", request()).await,
        Err(SdkError::Protocol)
    ));
    peer.await.unwrap();
}

#[tokio::test]
async fn oversized_response_is_refused() {
    let temp = TempDir::new("oversized");
    let response = json!({"ok": false, "kind": "refused", "message": "x".repeat(600_000)});
    let peer = fake_broker(temp.endpoint(), response).await;
    let sdk = PluginSdk::new(temp.endpoint(), "broker-secret".to_owned());
    assert!(matches!(
        sdk.ssh_exec("call-secret", request()).await,
        Err(SdkError::Protocol)
    ));
    let _ = peer.await;
}

#[tokio::test]
async fn success_with_a_refusal_field_is_a_protocol_error() {
    let temp = TempDir::new("success-with-message");
    let response = json!({
        "ok": true,
        "kind": "exec",
        "exit_code": 0,
        "stdout": "ok",
        "stderr": "",
        "duration_ms": 1,
        "stdout_truncated": false,
        "stderr_truncated": false,
        "message": "incompatible"
    });
    let peer = fake_broker(temp.endpoint(), response).await;
    let sdk = PluginSdk::new(temp.endpoint(), "broker-secret".to_owned());
    assert!(matches!(
        sdk.ssh_exec("call-secret", request()).await,
        Err(SdkError::Protocol)
    ));
    peer.await.unwrap();
}

#[tokio::test]
async fn refusal_with_an_exec_field_is_a_protocol_error() {
    let temp = TempDir::new("refusal-with-stdout");
    let response = json!({
        "ok": false,
        "kind": "refused",
        "message": "refused",
        "stdout": "incompatible"
    });
    let peer = fake_broker(temp.endpoint(), response).await;
    let sdk = PluginSdk::new(temp.endpoint(), "broker-secret".to_owned());
    assert!(matches!(
        sdk.ssh_exec("call-secret", request()).await,
        Err(SdkError::Protocol)
    ));
    peer.await.unwrap();
}

#[tokio::test]
async fn explicit_null_does_not_bypass_response_shape_checks() {
    for response in [
        json!({
            "ok": true,
            "kind": "exec",
            "exit_code": 0,
            "stdout": "ok",
            "stderr": "",
            "duration_ms": 1,
            "stdout_truncated": false,
            "stderr_truncated": false,
            "message": null
        }),
        json!({
            "ok": false,
            "kind": "refused",
            "message": "refused",
            "stdout": null
        }),
    ] {
        let temp = TempDir::new("explicit-null-shape");
        let peer = fake_broker(temp.endpoint(), response).await;
        let sdk = PluginSdk::new(temp.endpoint(), "broker-secret".to_owned());
        assert!(matches!(
            sdk.ssh_exec("call-secret", request()).await,
            Err(SdkError::Protocol)
        ));
        peer.await.unwrap();
    }
}

#[test]
fn call_token_metadata_is_required_and_bounded() {
    assert_eq!(
        call_token_from_meta(&json!({"summrise_call": "call-secret"})).unwrap(),
        "call-secret"
    );
    for meta in [
        json!({}),
        json!({"summrise_call": ""}),
        json!({"summrise_call": 1}),
        json!({"summrise_call": "x".repeat(513)}),
    ] {
        assert!(call_token_from_meta(&meta).is_err());
    }
}

#[test]
fn from_env_uses_exact_names_and_does_not_echo_values() {
    std::env::set_var(
        "SUMMRISE_PLUGIN_BROKER_ENDPOINT",
        "/tmp/super-secret-endpoint",
    );
    std::env::set_var("SUMMRISE_PLUGIN_BROKER_TOKEN", "super-secret-token");
    assert!(PluginSdk::from_env().is_ok());
    std::env::remove_var("SUMMRISE_PLUGIN_BROKER_ENDPOINT");
    std::env::remove_var("SUMMRISE_PLUGIN_BROKER_TOKEN");
    let error = PluginSdk::from_env().expect_err("missing env is typed");
    let text = error.to_string();
    assert!(!text.contains("super-secret"), "{text}");
}
