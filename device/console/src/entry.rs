//! The control plane's half of the entry door's stream calls.
//!
//! C4 of C5b M3b removed the unary entry arms (`auth.exchange`, `auth.refresh`, `route.grant`,
//! `http.request`) from the console: they now belong to `summrise-control` and the device entry.
//! What the console keeps is the stream carrier the device's entry door opens on its channel:
//! one `stream.request` opens an inner page stream (the `/ops/frames` feed) and relays its frames
//! down the channel, and the upstream receive arm feeds that stream. The assertion is still
//! verified against the console's own root key; the claimed route is checked against its own
//! forwardable enumeration (the claim is never believed on its own).
//!
//! **The assertion is the only thing that left.** The reply carries no session and no secret;
//! a refusal is one closed code and nothing else.

#[cfg(test)]
use std::sync::Arc;

#[cfg(test)]
use axum::Router;
#[cfg(test)]
use serde_json::{json, Value};
#[cfg(test)]
use summrise_protocol::{EntryCall, EntryReply, EntryStreamFrame, EntryStreamUp};

mod audit;

mod dispatch;

mod frames;

mod stream;

mod verify;

pub(crate) use dispatch::{
    install, EntryPrincipal, EntryStreamHandler, EntryStreamSink, EntryStreamUpHandler, FeedKey,
};

#[cfg(test)]
pub(crate) use dispatch::{build_handlers, MAX_ENTRY_STREAM_IN_FLIGHT};

pub(crate) use stream::{stream_cursor, stream_up_receive};
pub(crate) use verify::verify_assertion;

#[cfg(test)]
mod tests_stream;

#[cfg(test)]
mod tests {
    use super::frames::frames_stream;
    use super::*;
    use crate::config::{Config, OpsPolicy};
    use crate::http::{AppState, Console};
    use crate::workspace::PrincipalId;
    use summrise_protocol::StreamKind;

    pub(crate) const NOW: u64 = 1_700_000_000_000;

    /// A unique directory under the system temp directory, removed on drop.
    pub(crate) struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "summrise-console-entry-{}-{}-{label}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the test directory");
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A real console over a fresh data directory, with the entry listener on.
    pub(crate) fn console() -> (Console, TempDir) {
        console_inner(false)
    }

    /// [`console`] with an epoch subkey configured: the verify tests prove the subkey half of
    /// the entry assertion check.
    pub(crate) fn console_with_subkey_and_broker(_broker: &str) -> (Console, TempDir) {
        console_inner(true)
    }

    /// The epoch subkey `console_with_subkey_and_broker` configures: its private seed.
    pub(crate) const SUBKEY_SEED: [u8; 32] = [0x45; 32];

    fn console_inner(with_subkey: bool) -> (Console, TempDir) {
        let dir = TempDir::new("entry");
        let token = dir.path().join("operator.token");
        let key = dir.path().join("grant.key");
        std::fs::write(&token, "11".repeat(32)).unwrap();
        std::fs::write(&key, "22".repeat(32)).unwrap();
        // A new workspace opens at epoch 1, so the configured certificate names epoch 1: the
        // console chain-checks it here, at load, exactly as a deployment would.
        let subkey = if with_subkey {
            let key_file = dir.path().join("subkey.key");
            let certificate_file = dir.path().join("subkey.json");
            std::fs::write(&key_file, "45".repeat(32)).unwrap();
            let certificate = summrise_protocol::sign_subkey(
                &ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]),
                1,
                &ed25519_dalek::SigningKey::from_bytes(&SUBKEY_SEED).verifying_key(),
                NOW,
            );
            std::fs::write(
                &certificate_file,
                serde_json::to_vec(&certificate).expect("the certificate is JSON"),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o600))
                    .unwrap();
            }
            Some(crate::SubkeyConfig {
                key_file,
                certificate_file,
                min_epoch: 0,
            })
        } else {
            None
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in [&token, &key] {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
        let config = Config {
            operator_token_file: token,
            grant_key_file: key,
            subkey,
            data: dir.path().to_path_buf(),
            bind: "127.0.0.1".parse().unwrap(),
            port: 0,
            access: None,
            trusted_proxy: None,
            ops_policy: OpsPolicy::default(),
            mesh_broker: None,
            mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
            ops_frame_upstream: None,
            ops_device_token_file: None,
            ops_frame_device: None,
            version: "entry-test".to_owned(),
            entry_listener: true,
        };
        let console = Console::load_with_clock(&config, || NOW).expect("the console loads");
        // A fresh workspace has epoch 0 and an epoch-bearing assertion never does: the console
        // bumps it at install time. The test states the post-install fact directly.
        console.app().workspace.lock().unwrap().grant_epoch = 1;
        (console, dir)
    }

    /// A real Ed25519 point: an arbitrary hex string is not one, and the mint says so.
    pub(crate) fn holder() -> String {
        crate::hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[0x33; 32])
                .verifying_key()
                .as_bytes(),
        )
    }

    /// The channel caller every entry test presents: a fixed 64-hex device id. The exchange
    /// arm never reads it; the route arm signs it as `caller`, byte for byte.
    pub(crate) fn caller_id() -> String {
        "55".repeat(32)
    }

    /// One inner `entry.request.v1` body with the request line spelled out.
    pub(crate) fn http_call(
        assertion: &str,
        method: &str,
        route: &str,
        path: &str,
        body_b64: Option<&str>,
        request_id: &str,
    ) -> Value {
        json!({
            "schema": "entry.request.v1",
            "method": method,
            "route": route,
            "path": path,
            "query": null,
            "headers": { "accept": "application/json" },
            "body_b64": body_b64,
            "assertion": assertion,
            "entry_device": "cd".repeat(32),
            "request_id": request_id,
        })
    }

    /// A real assertion minted directly by the console's root key, the way an operator's
    /// session identity is minted at the hub entry now that `auth.exchange` is the control role's
    /// arm. The stream half verifies it against the same key, so the assertion is the real shape.
    pub(crate) fn minted_assertion(console: &Console) -> String {
        let app = console.app();
        let workspace = crate::http::lock(&app.workspace).clone();
        let caller = crate::assertion::Caller {
            principal: crate::workspace::Principal {
                workspace: workspace.id,
                role: crate::workspace::Role::Admin,
                principal: PrincipalId::OWNER,
            },
            services: None,
            allow_destructive: false,
            device_scope: None,
            credential_expires_at_ms: None,
        };
        let request = crate::assertion::MintRequest {
            holder: holder(),
            audience: "workspace".to_owned(),
            ttl_ms: None,
        };
        let minted = crate::assertion::mint_configured(
            &app.grant_key,
            app.subkey.as_ref(),
            &caller,
            &request,
            &workspace,
            (app.now)(),
        )
        .expect("the root key mints an assertion for the holder");
        serde_json::to_string(&minted.envelope.to_value()).expect("the assertion serializes")
    }

    pub(crate) fn stream_body(assertion: &str, route: &str, path: &str, request_id: &str) -> Value {
        http_call(assertion, "GET", route, path, None, request_id)
    }

    pub(crate) fn collecting_sink() -> (
        EntryStreamSink,
        Arc<std::sync::Mutex<Vec<EntryStreamFrame>>>,
    ) {
        let frames = Arc::new(std::sync::Mutex::new(Vec::new()));
        let held = Arc::clone(&frames);
        (
            Arc::new(move |frame| {
                let held = Arc::clone(&held);
                Box::pin(async move {
                    held.lock().unwrap().push(frame);
                    true
                })
            }),
            frames,
        )
    }

    pub(crate) fn stream_handlers(
        router: Router,
        app: &AppState,
    ) -> (EntryStreamHandler, EntryStreamUpHandler) {
        let built = build_handlers(router, Arc::clone(app), true);
        (built.stream, built.stream_up)
    }

    /// The frame discipline a stream sink observes, asserted from the frames alone: every sent
    /// frame is one the protocol's own `validate()` accepts, `seq` is dense from 0, and exactly
    /// one terminal frame (`end` or `error`) closes the stream as its last frame - an `error`
    /// terminal is never followed by an `end`.
    pub(crate) fn assert_stream_frame_discipline(frames: &[EntryStreamFrame]) {
        assert!(!frames.is_empty(), "a stream sends at least one frame");
        for (index, frame) in frames.iter().enumerate() {
            assert!(
                frame.validate().is_ok(),
                "frame {index} passes EntryStreamFrame::validate(): {frame:?}"
            );
            assert_eq!(
                frame.seq, index as u64,
                "seq is dense from 0 (frame {index}): {frames:?}"
            );
        }
        let terminals: Vec<usize> = frames
            .iter()
            .enumerate()
            .filter(|(_, frame)| frame.kind != StreamKind::Chunk)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(terminals.len(), 1, "exactly one terminal frame: {frames:?}");
        assert_eq!(
            terminals[0],
            frames.len() - 1,
            "nothing is sent after the terminal: {frames:?}"
        );
        if frames[terminals[0]].kind == StreamKind::Error {
            assert!(
                !frames.iter().any(|frame| frame.kind == StreamKind::End),
                "an error terminal is never followed by an end: {frames:?}"
            );
        }
    }

    // --- S2: the `/ops/frames` stream half reads the frame hub ---

    /// One `stream.request` body for the WS-only frames route, with its `?target=` query.
    fn frames_body(assertion: &str, query: Option<&str>, request_id: &str) -> Value {
        let mut body = stream_body(assertion, "ops.frames", "/ops/frames", request_id);
        body["query"] = match query {
            Some(query) => json!(query),
            None => Value::Null,
        };
        body
    }

    /// The JSON one stream chunk carried, decoded from its base64 body.
    fn chunk_json(frame: &EntryStreamFrame) -> Value {
        let bytes = crate::captures::decode_base64(
            frame.body_b64.as_deref().expect("a chunk carries a body"),
        )
        .expect("the chunk body is base64");
        serde_json::from_slice(&bytes).expect("the chunk body is JSON")
    }

    #[tokio::test]
    async fn frames_stream_relays_hub_messages_and_ends_after_e6() {
        let (console, _dir) = console();
        let app = console.app();
        let assertion = minted_assertion(&console);
        let registry = app.ops_frames_registry().clone();
        registry.install_test_feed("t1");
        let (stream_handler, _up) = stream_handlers(console.router(), &app);
        let (sink, frames) = collecting_sink();
        let task = tokio::spawn(stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                frames_body(
                    &assertion,
                    Some("target=t1"),
                    "77777777777777777777777777777777",
                ),
            ),
            sink,
        ));
        // The handler takes its subscription asynchronously: a broadcast with no receiver
        // drops a message, so a publish waits for the viewer count it creates.
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
        while registry.counts().viewers != 1 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the frame subscription is taken"
            );
            tokio::task::yield_now().await;
        }
        registry.publish_test("t1", json!({ "frame": { "frame_id": "dev:1:7" } }));
        registry.publish_test("t1", json!({ "gap": { "reason": "relay_rejected" } }));
        registry.publish_test(
            "t1",
            json!({
                "empty_state": { "code": "E6-no-managed-chrome", "key": "E6" },
                "transport": "none",
                "label": "no managed Chrome pack",
            }),
        );
        let outcome = tokio::time::timeout(tokio::time::Duration::from_secs(5), task)
            .await
            .expect("E6 ends the stream")
            .expect("the stream task joins");
        assert_eq!(outcome, None, "an opened stream sends no unary reply");
        let frames = frames.lock().unwrap();
        assert_stream_frame_discipline(&frames);
        assert_eq!(
            frames.len(),
            4,
            "two hub messages, E6 and one end: {frames:?}"
        );
        assert_eq!(chunk_json(&frames[0])["frame"]["frame_id"], "dev:1:7");
        assert_eq!(chunk_json(&frames[1])["gap"]["reason"], "relay_rejected");
        assert_eq!(
            chunk_json(&frames[2])["empty_state"]["key"],
            "E6",
            "E6 is relayed verbatim"
        );
        assert_eq!(frames[3].kind, StreamKind::End);
        assert_eq!(
            registry.counts().viewers,
            0,
            "the subscription is released with the body"
        );
    }

    #[tokio::test]
    async fn frames_stream_refuses_when_the_hub_is_full() {
        let (console, _dir) = console();
        let app = console.app();
        let assertion = minted_assertion(&console);
        let registry = app.ops_frames_registry().clone();
        registry.install_test_feed("t1");
        let held = registry.fill_test_viewers(&app, "t1");
        let (stream_handler, _up) = stream_handlers(console.router(), &app);
        let (sink, frames) = collecting_sink();
        let refused = stream_handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                frames_body(
                    &assertion,
                    Some("target=t1"),
                    "88888888888888888888888888888888",
                ),
            ),
            sink,
        )
        .await;
        assert_eq!(refused, Some(EntryReply::refused("viewer_limit")));
        assert!(
            frames.lock().unwrap().is_empty(),
            "a refused stream sends no frames"
        );
        drop(held);
    }

    #[tokio::test]
    async fn frames_stream_without_a_resolvable_target_keeps_the_route_answer() {
        let (console, _dir) = console();
        let app = console.app();
        // No target named and no fixed target configured: the WS door would be list-only, and
        // the stream half has no hub to read, so the caller keeps the route's ordinary answer.
        assert!(
            frames_stream(&app, &json!({ "query": null }), caller_id().as_str())
                .await
                .is_none()
        );
        // An invalid target is refused by that same route answer, not turned into a hub read.
        assert!(frames_stream(
            &app,
            &json!({ "query": "target=a/b" }),
            caller_id().as_str()
        )
        .await
        .is_none());
    }
}
