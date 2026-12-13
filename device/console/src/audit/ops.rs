//! The Ops replay substrate's assembly: the ring is [`replay`], the resume cursor [`cursor`] and
//! the wire vocabulary [`gap`], re-exported here so every `crate::audit::*` path is unchanged.

mod cursor;
mod gap;
mod replay;

pub(crate) use cursor::{LastEventId, OpsReplay};
pub(crate) use gap::{GapEvent, GapReason, OpsFrame};
pub(crate) use replay::OpsReplayBuffer;

#[cfg(test)]
mod tests;
