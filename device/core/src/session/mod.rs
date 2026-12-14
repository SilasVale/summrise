//! The session state machine (design §4.3): five states, five legal moves, no way back — and who
//! holds the session and what it is for (design §2.1).
//!
//! The states are [`crate::state::SessionState`], re-exported here. The wire document and the state
//! machine must name the same states; a second enum would force a conversion on every session row
//! and give "is this session alive?" two answers.
//!
//! Beside the machine, and deliberately not part of it: a [`Holder`] (the door that created the
//! session — attribution, never authority) and an optional [`Goal`] (one attributed sentence saying
//! what the session is for). Neither moves the state machine, neither is persisted, and neither
//! gates anything.

pub use crate::state::SessionState;

mod goal;
mod holder;
mod transition;

pub use goal::*;
pub use holder::*;
pub use transition::*;
