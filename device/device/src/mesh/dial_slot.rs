//! The served-session dial slot and the authority a dialed frame carries.
//!
//! Split out of `mesh.rs` as a behavior-preserving move; `mesh.rs` re-exports these items at
//! `crate::mesh::*` and the mesh tests reach them through `super::*`.

use std::sync::{Arc, Mutex};

use serde_json::Value;
use summrise_mesh::DialHandle;

use super::DialError;

/// The one authority a dialed frame carries: today's console grant, or the portable principal
/// credential a browser entry forwards. Exactly one is ever present.
pub(crate) enum CallAuthority {
    /// The console-signed capability grant (the shipped path).
    Grant(summrise_core::grant::GrantEnvelope),
    /// The portable principal credential (P5-5's entry node forwards it unchanged). Boxed: it is
    /// several times the grant's size and travels once per call.
    Principal(Box<summrise_protocol::PrincipalCredential>),
}

impl CallAuthority {
    /// The frame member this authority travels as, with its wire value.
    ///
    /// A serialization failure is the dial's own `UnexpectedAnswer`: the caller never sent a
    /// malformed authority, so nothing about the peer's answer is involved.
    pub(crate) fn member(self) -> Result<(&'static str, Value), DialError> {
        match self {
            CallAuthority::Grant(grant) => Ok((
                "grant",
                serde_json::to_value(grant).map_err(|_| DialError::UnexpectedAnswer)?,
            )),
            CallAuthority::Principal(principal) => Ok((
                "principal",
                serde_json::to_value(*principal).map_err(|_| DialError::UnexpectedAnswer)?,
            )),
        }
    }
}
/// The shared slot a serving session publishes its dial handle into, per join generation.
///
/// `run` takes the session's [`ServeHalf`] first, moves the session into a
/// [`DialHandle`] and publishes it here with a fresh generation on every re-join;
/// when that session stops serving, `run` clears the handle (generation kept):
/// a `None` handle is the dead-session signal a reader must refuse on, because
/// the generation alone cannot distinguish live from dead between publishes.
/// a reader (the entry target path) compares generations and drops channels
/// dialed under an older one, because that session is dead.
#[derive(Clone, Default)]
pub(crate) struct DialSlot {
    inner: Arc<Mutex<DialSlotInner>>,
}

#[derive(Default)]
struct DialSlotInner {
    generation: u64,
    handle: Option<DialHandle>,
}

impl DialSlot {
    pub(crate) fn new() -> DialSlot {
        DialSlot::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, DialSlotInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Publish `handle` as the dial handle of `generation`, replacing any older one.
    pub(crate) fn publish(&self, generation: u64, handle: DialHandle) {
        let mut inner = self.lock();
        inner.generation = generation;
        inner.handle = Some(handle);
    }

    /// Drop the current handle without advancing the generation: the session that
    /// published it has stopped serving, so a reader must not dial it as if live.
    /// The generation is retained so the next publish is still strictly newer.
    pub(crate) fn clear(&self) {
        let mut inner = self.lock();
        inner.handle = None;
    }

    /// The current generation and dial handle, if a session has joined.
    #[allow(dead_code)] // the entry target reader lands with C3-5 S3; this slice is the publish side
    pub(crate) fn snapshot(&self) -> (u64, Option<DialHandle>) {
        let inner = self.lock();
        (inner.generation, inner.handle.clone())
    }
}
