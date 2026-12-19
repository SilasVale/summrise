//! The device's decisions as values.
//!
//! `summrise-core` is the half of the device that can be tested anywhere: it opens no socket, reads no
//! file, starts no process and asks no clock. Windows behaviour lives in the two runtimes that depend
//! on it, so a rule that decides who may act, what a session may become, or what the state document
//! means is proven on the build machine before it reaches a device. The update decision is **not**
//! here: it lives in `summrise-release` (`select`), the crate the wired downloader calls.
#![forbid(unsafe_code)]

pub mod auth;
pub mod capabilities;
pub mod event;
pub mod grant;
pub mod manifest;
pub mod mesh;
pub mod plugins;
pub mod receipt;
pub mod registry;
pub mod repair_task;
pub mod session;
pub mod state;
pub mod task;
pub mod txn;
mod update;

pub use auth::{
    authorize, ApprovalState, Ctx, Decision, DenyReason, Grant, Subject, ToolCall, Transport,
};
pub use event::{Family, RowKind};
pub use manifest::{Manifest, Version, VersionError};
pub use mesh::{backoff, GiveUpReason, Path, PathAction, PathEvent, PathState, RelayReason};
pub use receipt::{canonical_message, OutputScope, ReceiptError, ReceiptFacts};
pub use registry::{
    is_destructive, session_arg, tool, txn_policy, Capability, ToolDef, TxnPolicy, BOOTSTRAP_TXNS,
    CAPABILITIES, EXEMPT_READ_TXNS, WORKING_TXN_ARG,
};
pub use session::{
    may_operate_session, may_write_goal, transition, validate_goal, Goal, GoalError, Holder,
    HolderKind, TransitionError, GOAL_MAX_CHARS,
};
pub use state::{
    Baseline, Install, LastVerdict, RolledBackArtifact, Service, ServiceState, SessionKind,
    SessionRow, SessionState, State, StateError, Update, UpdateCheck, UpdateCheckTrigger,
    UpdateOutcome, UpdatePhase, VerdictOutcome, MAX_ROLLED_BACK, SCHEMA_VERSION,
};
pub use task::{
    bounded_task_text, device_prefix, parse_plan_input, validate_key, validate_reason,
    validate_step_title, validate_title, ClientAttribution, Plan, PlanStep, TaskId, TaskOrigin,
    TaskState, TaskTextError, FLEET_TOKEN_CLIENT_NAME, LOCAL_AI_CLIENT_NAME,
    MAX_OPEN_TASKS_PER_HOLDER, MAX_RETAINED_TASKS, MAX_TASK_SESSIONS, TASK_CAPACITY_EVICT_IDLE_MS,
    TASK_CLIENT_NAME_MAX_CHARS, TASK_CLIENT_VERSION_MAX_CHARS, TASK_IDLE_MAX_MS, TASK_IDLE_MIN_MS,
    TASK_IDLE_TIMEOUT_MS, TASK_KEY_MAX_CHARS, TASK_LIST_DEFAULT_LIMIT, TASK_LIST_MAX_LIMIT,
    TASK_PLAN_MAX_STEPS, TASK_REASON_MAX_CHARS, TASK_STEP_TITLE_MAX_CHARS, TASK_TITLE_MAX_CHARS,
};
pub use txn::{
    may_begin, may_end, SessionRef, Txn, TxnError, TxnId, TxnState, MAX_OPEN_TXNS,
    MAX_RETAINED_TXNS, TXN_PURPOSE_MAX_CHARS, TXN_REASON_MAX_CHARS,
};
