//! A session as the state document carries it: its row, the backend it is attached to and the
//! state-machine value.

use serde::{Deserialize, Serialize};

/// One session, as the telemetry document carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionRow {
    /// The session's id.
    pub id: String,
    /// Which backend the session is attached to.
    pub kind: SessionKind,
    /// Where the session is in its state machine.
    pub state: SessionState,
}

/// What a session is attached to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionKind {
    /// A pseudo-terminal on this machine.
    Pty,
    /// An SSH connection.
    Ssh,
    /// A serial port.
    Serial,
}

/// The five states a session may be in (design §4.3), and no others.
///
/// The schema is the wire half of the state machine: which transitions are legal is a rule the
/// session module decides, but a document that names a sixth state is not a state document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionState {
    /// Being created.
    Creating,
    /// Live and taking work.
    Attached,
    /// Live but with no client.
    Detached,
    /// Finished and reclaimed.
    Reaped,
    /// Closed before being reaped.
    Closed,
}
