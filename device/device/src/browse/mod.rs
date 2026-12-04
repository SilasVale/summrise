//! The browse broker (design v2, P1-A): a hidden `summrise-device` subcommand that owns the one
//! managed headless browser, its CDP sessions, and the OS-enforced memory ceiling.
//!
//! `broker` owns the loopback HTTP contract and the lifecycle state machine; `cdp` is the
//! deadline-bounded WebSocket client; `limits` holds the application-level ceilings. The platform
//! process-tree helper lives in `crate::winsys`.

pub mod broker;
pub mod cdp;
pub mod limits;
pub mod ops_frames;
pub mod redact;

pub use broker::from_args;
