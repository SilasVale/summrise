//! The mounted route: viewer caps and the auth gate.

use super::*;

/// **THE NINTH VIEWER OF ONE FEED AND THE SEVENTEENTH OF THE PROCESS ARE REFUSED 503**, with
/// `Retry-After: 2`, and the refusal disturbs nobody already watching.
#[tokio::test]
async fn viewer_caps_refuse_and_never_kill_the_stream() {
    let door = test_support::auth_door();
    let cookie = door.live_cookie();
    let limits = RelayLimits::default();
    let terminal = door
        .state
        .feeds
        .get_or_create(terminal_key("dev1", "sess1"), limits);
    let mut held = Vec::new();
    for _ in 0..8 {
        held.push(
            terminal
                .subscribe(&door.state.viewer_caps)
                .expect("within the per-feed cap"),
        );
    }
    let answer = ask_terminal(&door, &cookie, "/terminal/dev1/sess1/stream").await;
    assert_eq!(answer.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.1.as_deref(), Some("2"), "Retry-After");
    assert_eq!(answer.2["error"], "entry_stream_limit");
    assert_eq!(terminal.viewers(), 8, "the held viewers were not evicted");

    // Eight more elsewhere: sixteen process-wide, so a first viewer on another instance is
    // refused by the shared cap even though its own feed is empty.
    let other = door.state.feeds.get_or_create(
        FeedKey::Terminal {
            device: "dev3".to_owned(),
            session: "sess3".to_owned(),
        },
        limits,
    );
    for _ in 0..8 {
        held.push(
            other
                .subscribe(&door.state.viewer_caps)
                .expect("within the total cap"),
        );
    }
    let fresh = door
        .state
        .feeds
        .get_or_create(terminal_key("dev2", "sess2"), limits);
    let answer = ask_terminal(&door, &cookie, "/terminal/dev2/sess2/stream").await;
    assert_eq!(answer.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.1.as_deref(), Some("2"), "Retry-After");
    assert_eq!(answer.2["error"], "entry_stream_limit");
    assert_eq!(fresh.viewers(), 0, "the refused viewer opened no stream");
    assert_eq!(door.state.viewer_caps.used(), 16);

    // The streams that were already open keep delivering: a chunk published after the
    // refusals still reaches a held viewer.
    terminal
        .publish(Arc::from(&b"event: output\ndata: {}\n\n"[..]))
        .expect("the feed is alive");
    let mut first = held.remove(0);
    assert!(matches!(
        first.next().await,
        Some(FeedEvent::Chunk(chunk)) if &chunk[..] == b"event: output\ndata: {}\n\n"
    ));
    drop(held);
}

/// **NO COOKIE IS THE CLOSED AUTH REFUSAL, NOT A 501, AND NOTHING TRAVELS UPSTREAM**; without
/// an auth state the mounted row keeps N5's 501.
#[tokio::test]
async fn no_cookie_refused_and_auth_none_stays_501() {
    let door = test_support::auth_door();
    for cookie in [None, Some("summrise_entry=not-an-assertion")] {
        let mut builder = Request::builder()
            .uri("/terminal/dev1/sess1/stream")
            .header("host", "localhost");
        if let Some(cookie) = cookie {
            builder = builder.header("cookie", cookie);
        }
        let answer = door
            .router()
            .oneshot(with_peer(builder.body(Body::empty()).expect("a request")))
            .await
            .expect("the router");
        assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
        let body = to_bytes(answer.into_body(), usize::MAX)
            .await
            .expect("the body");
        let body: Value = serde_json::from_slice(&body).expect("the closed body");
        assert_eq!(body["error"], "entry_auth_required");
        assert_eq!(body["route"], "terminal.stream");
    }
    assert_eq!(
        door.control.seen().len(),
        0,
        "a refused open never reaches upstream"
    );

    // auth=None is C3-2's door: the row answers the same closed 501 the placeholder did.
    let router = crate::entry::door::public_router(test_support::state());
    let answer = router
        .oneshot(with_peer(
            Request::builder()
                .uri("/terminal/dev1/sess1/stream")
                .header("host", "localhost")
                .body(Body::empty())
                .expect("a request"),
        ))
        .await
        .expect("the router");
    assert_eq!(answer.status(), StatusCode::NOT_IMPLEMENTED);
    let body = to_bytes(answer.into_body(), usize::MAX)
        .await
        .expect("the body");
    let body: Value = serde_json::from_slice(&body).expect("the closed body");
    assert_eq!(body["error"], "entry_not_routed");
    assert_eq!(body["route"], "terminal.stream");
}

// ---- C5a-S3: the mesh opener seam ----

use std::sync::{Arc, Mutex};

use base64::Engine as _;
use summrise_protocol::{EntryCall, EntryStreamFrame, StreamKind, ENTRY_CALL_VERSION};

use crate::entry::upstream::{
    MeshStreamSource, TerminalStreamOpener, UpstreamError, UpstreamFuture,
};

/// A scripted mesh opener: records the expected device and the open call it was
/// handed, then serves the queued stream frames — or refuses outright.
struct ScriptedMeshOpener {
    seen: Arc<Mutex<Vec<String>>>,
    frames: Vec<EntryStreamFrame>,
    refuse: Option<UpstreamError>,
}

impl TerminalStreamOpener for ScriptedMeshOpener {
    fn open_terminal<'a>(
        &'a self,
        call: EntryCall,
        expected_device: &'a str,
    ) -> UpstreamFuture<'a, Result<MeshStreamSource, UpstreamError>> {
        let path = call
            .body
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        self.seen
            .lock()
            .expect("the recording lock")
            .push(format!("{expected_device}|{}|{path}", call.op));
        let refuse = self.refuse.clone();
        let frames = self.frames.clone();
        Box::pin(async move {
            if let Some(error) = refuse {
                return Err(error);
            }
            let (tx, rx) = tokio::sync::mpsc::channel(frames.len().max(1));
            for frame in frames {
                let _ = tx.send(Ok(frame)).await;
            }
            Ok(MeshStreamSource::from_receiver(
                "terminal.stream".to_owned(),
                rx,
            ))
        })
    }
}

fn mesh_frame(seq: u64, kind: StreamKind, body: &[u8]) -> EntryStreamFrame {
    EntryStreamFrame {
        v: ENTRY_CALL_VERSION,
        kind,
        seq,
        body_b64: Some(crate::mcp::BASE64.encode(body)),
        code: None,
    }
}

/// **WITH A MESH OPENER WIRED, THE HANDLER OPENS OVER THE MESH**: the device the
/// path names reaches the opener as the expected device, the marker bytes reach
/// the viewer, and the console control plane is never asked (no `stream_open`
/// fallback ran).
#[tokio::test]
async fn a_wired_mesh_opener_serves_the_terminal_stream() {
    let mut door = test_support::auth_door();
    let seen = Arc::new(Mutex::new(Vec::new()));
    door.state.terminal_streams = Some(Arc::new(ScriptedMeshOpener {
        seen: Arc::clone(&seen),
        frames: vec![
            mesh_frame(
                0,
                StreamKind::Chunk,
                b"event: output\ndata: {\"data\":\"marker-handler\",\"cursor\":1}\n\n",
            ),
            EntryStreamFrame {
                v: ENTRY_CALL_VERSION,
                kind: StreamKind::End,
                seq: 1,
                body_b64: None,
                code: None,
            },
        ],
        refuse: None,
    }));
    let cookie = door.live_cookie();
    let request = Request::builder()
        .uri("/terminal/dev1/sess1/stream")
        .header("host", "localhost")
        .header("cookie", cookie)
        .body(Body::empty())
        .expect("a request");
    let answer = door
        .router()
        .oneshot(with_peer(request))
        .await
        .expect("the router");
    assert_eq!(answer.status(), StatusCode::OK);
    let body = to_bytes(answer.into_body(), usize::MAX)
        .await
        .expect("the body");
    let text = String::from_utf8(body.to_vec()).expect("SSE is UTF-8");
    assert!(
        text.contains("marker-handler"),
        "the marker crosses: {text}"
    );
    assert_eq!(
        seen.lock().expect("the recording lock").as_slice(),
        ["dev1|stream.request|/terminal/dev1/sess1/stream"],
        "the opener was handed the path's device as expected"
    );
    assert_eq!(
        door.control.seen().len(),
        0,
        "the console link was never asked: the mesh opener replaced stream_open"
    );
}

/// **A REFUSED MESH OPEN IS THE UPSTREAM REFUSAL, NEVER A SILENT CONSOLE RETRY**:
/// the handler answers the closed 503 and the console fallback does not run.
#[tokio::test]
async fn a_refused_mesh_open_answers_the_upstream_refusal() {
    let mut door = test_support::auth_door();
    let seen = Arc::new(Mutex::new(Vec::new()));
    door.state.terminal_streams = Some(Arc::new(ScriptedMeshOpener {
        seen: Arc::clone(&seen),
        frames: Vec::new(),
        refuse: Some(UpstreamError::Unavailable),
    }));
    let cookie = door.live_cookie();
    let (status, _retry, body) = ask_terminal(&door, &cookie, "/terminal/dev1/sess1/stream").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "entry_upstream_unavailable");
    assert_eq!(body["route"], "terminal.stream");
    assert_eq!(
        seen.lock().expect("the recording lock").len(),
        1,
        "the mesh opener was asked exactly once"
    );
    assert_eq!(
        door.control.seen().len(),
        0,
        "no silent console fallback after a mesh refusal"
    );
}
