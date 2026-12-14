use std::sync::atomic::Ordering;

use summrise_protocol::ServiceName;

use super::inbound::{deliver, Unsolicited};
use super::*;
use crate::grants::Grant;

fn grant() -> GrantEnvelope {
    GrantEnvelope {
        grant: Grant {
            device_id: "ab".repeat(32),
            tools: vec!["files.read".to_owned()],
            expires_at_ms: u64::MAX,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch: 0,
        },
        signature: "00".repeat(64),
    }
}

fn device_id() -> String {
    "ab".repeat(32)
}

/// A deterministic workspace; `fixture` never mints a real identity.
fn ws(index: u8) -> WorkspaceId {
    crate::workspace::Workspace::fixture(index).id
}

/// A registry whose clock the test moves by hand, so presence is a number rather than a sleep.
fn registry_with_clock(start_ms: u64) -> (ChannelRegistry, Arc<AtomicU64>) {
    ChannelRegistry::test_with_clock(start_ms)
}

fn names(values: &[&str]) -> Vec<ServiceName> {
    values
        .iter()
        .map(|value| ServiceName::parse(value).expect("test name is valid"))
        .collect()
}

fn status(text: Value) -> Unsolicited {
    deliver(
        &Mutex::new(HashMap::new()),
        &Mutex::new(HashMap::new()),
        &text.to_string(),
    )
    .expect("an id-less frame is a status frame")
}

/// A signed control frame as the console writes it, carrying only the epoch a test reads.
fn control(epoch: u64) -> String {
    json!({ "id": 0, "control": { "grant_epoch": epoch } }).to_string()
}

fn epoch_of(frame: &Value) -> u64 {
    frame["control"]["grant_epoch"]
        .as_u64()
        .expect("the epoch rides the frame")
}

/// A live device that advertised control state, owned by this store's namespace, with an
/// injected clock. Returns the console side of its channel and the clock.
async fn controlled_device(
    start_ms: u64,
) -> (ChannelRegistry, TestChannel, String, Arc<AtomicU64>) {
    let (registry, clock) = registry_with_clock(start_ms);
    let id = device_id();
    registry.admit_for(&id, &registry.local);
    let open = registry.open_for_test(&id).await;
    registry.record_frame(&id, open.generation);
    registry.announce_control_state(&id, 1);
    (registry, open, id, clock)
}

/// Fill a device's outbound queue so the next control write is refused, as a wedged socket's
/// would be. The frames are real control frames; the test drains them when it needs room.
fn fill_queue(registry: &ChannelRegistry, device_id: &str) {
    for _ in 0..CHANNEL_CAPACITY {
        assert!(
            registry.send_control(device_id, control(1)),
            "the queue has room until it is full"
        );
    }
    assert!(
        !registry.send_control(device_id, control(1)),
        "one past the capacity is refused"
    );
}

mod control;
mod directory;
mod entry_stream;
mod frames;
mod presence;
mod principal;
mod registration;
mod subscriptions;
pub(super) mod support;
mod timeouts;
