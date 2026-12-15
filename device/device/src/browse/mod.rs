//! The browse broker (design v2, P1-A): a hidden `summrise-device` subcommand that owns the one
//! managed headless browser, its CDP sessions, and the OS-enforced memory ceiling.
//!
//! `broker` owns the loopback HTTP contract and the lifecycle state machine; `cdp` is the
//! deadline-bounded WebSocket client; `limits` holds the application-level ceilings. The platform
//! process-tree helper lives in `crate::winsys`.

pub mod broker;
pub mod cdp;
pub mod limits;
// The old local Ops-workspace frame route (`http/ops.rs`) is unmounted (Ops retired
// 2026-12-14); the frame contracts and their tests stay for the streaming lanes. The items
// only that route reached are retained narrowly until the split-delete batch.
#[allow(dead_code)]
pub mod ops_frames;
pub mod redact;

pub use broker::from_args;
