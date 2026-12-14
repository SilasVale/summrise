//! Test support shared by the channels tests: the console side of a channel with no socket.
//!
//! [`TestChannel`] reads what the console actually wrote (after the same serialization the socket
//! gets) and answers into the same pending map the serve loop fills, so a test reads the wire
//! rather than a mock of it. The helpers on [`ChannelRegistry`] build registries for tests in
//! sibling modules.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde_json::Value;
use tokio::sync::mpsc;

use summrise_protocol::ServiceName;

use crate::workspace::WorkspaceId;

use super::super::{lock, Answered, ChannelRegistry, Outbound, Pending, Reply};

/// The console's side of a channel with no socket behind it, for tests that drive a real route.
///
/// The frames are what the console actually wrote (after the same serialization the socket gets),
/// and the answer goes into the same pending map the serve loop fills, so a test reads the wire
/// rather than a mock of it.
#[cfg(test)]
pub(crate) struct TestChannel {
    /// The live generation this console side belongs to: a test records frames for it.
    pub(super) generation: u64,
    commands: mpsc::Receiver<Outbound>,
    pending: Pending,
}

#[cfg(test)]
impl TestChannel {
    /// The next text frame the console wrote, accepted as a live socket would accept it.
    pub(crate) async fn next_frame(&mut self) -> Value {
        loop {
            match self.commands.recv().await.expect("the channel stays open") {
                Outbound::Text {
                    frame, accepted, ..
                } => {
                    let _ = accepted.send(Ok(()));
                    return serde_json::from_str(&frame).expect("the console writes JSON frames");
                }
                Outbound::Control { .. } => continue,
                Outbound::Close(reason) => panic!("the channel closed before a frame: {reason}"),
            }
        }
    }

    /// The next control-only frame the console wrote, skipping call traffic.
    pub(crate) async fn next_control_frame(&mut self) -> Value {
        loop {
            match self.commands.recv().await.expect("the channel stays open") {
                Outbound::Control { frame } => {
                    return serde_json::from_str(&frame).expect("the console writes JSON frames");
                }
                Outbound::Text { accepted, .. } => {
                    let _ = accepted.send(Ok(()));
                }
                Outbound::Close(reason) => {
                    panic!("the channel closed before a control frame: {reason}")
                }
            }
        }
    }

    /// The next control-only frame if one is already queued, without waiting.
    pub(crate) fn try_control_frame(&mut self) -> Option<Value> {
        loop {
            match self.commands.try_recv() {
                Ok(Outbound::Control { frame }) => {
                    return Some(serde_json::from_str(&frame).expect("the console writes JSON"));
                }
                Ok(Outbound::Text { accepted, .. }) => {
                    let _ = accepted.send(Ok(()));
                }
                Ok(Outbound::Close(reason)) => {
                    panic!("the channel closed before a control frame: {reason}")
                }
                Err(_) => return None,
            }
        }
    }

    /// Answer request `id` the way a device would: a result or an error envelope.
    pub(crate) fn answer(&self, id: u64, reply: Result<Value, Value>) {
        let sender = lock(&self.pending)
            .remove(&id)
            .unwrap_or_else(|| panic!("request {id} is waiting"));
        let _ = sender.send(Ok(Answered {
            reply: match reply {
                Ok(value) => Reply::Result(value),
                Err(value) => Reply::Error(value),
            },
            journal_seq: None,
        }));
    }
}

#[cfg(test)]
impl ChannelRegistry {
    /// Open a channel with no socket: the test reads what the console wrote and answers it.
    pub(crate) async fn open_for_test(&self, device_id: &str) -> TestChannel {
        let open = self.open(device_id).await;
        TestChannel {
            generation: open.generation,
            commands: open.commands,
            pending: open.pending,
        }
    }

    /// A registry whose clock a test moves by hand, for tests in sibling modules (the router's).
    pub(crate) fn test_with_clock(start_ms: u64) -> (Self, Arc<AtomicU64>) {
        let clock = Arc::new(AtomicU64::new(start_ms));
        let reader = clock.clone();
        let mut registry = Self::new();
        registry.now = Arc::new(move || reader.load(Ordering::Relaxed));
        (registry, clock)
    }

    /// Bring `device_id` online in `workspace` with `services`, for tests in sibling modules.
    pub(crate) async fn test_bring_online(
        &self,
        workspace: &WorkspaceId,
        device_id: &str,
        services: &[&str],
    ) {
        self.admit_for(device_id, workspace);
        let open = self.open(device_id).await;
        self.record_frame(device_id, open.generation);
        let names: Vec<ServiceName> = services
            .iter()
            .map(|name| ServiceName::parse(name).expect("a test service name"))
            .collect();
        self.register_services(device_id, open.generation, &names);
    }
}
