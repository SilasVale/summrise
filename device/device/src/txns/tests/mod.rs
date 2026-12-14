//! The txns module's tests, one file per cluster.

use super::*;
use summrise_core::txn::{WorkSessionId, MAX_OPEN_TXNS, MAX_RETAINED_TXNS};
mod begin;
mod lifecycle;
mod receipt;
mod slots;

fn holder(kind: HolderKind, token_id: Option<&str>) -> Holder {
    Holder {
        kind,
        token_id: token_id.map(str::to_owned),
    }
}

fn session(id: &str) -> SessionRef {
    SessionRef::new(id)
}

fn begin(registry: &TxnRegistry, by: Holder, session: Option<SessionRef>) -> Result<Txn, TxnError> {
    registry.begin(by, "a unit of work", session, None, 10)
}
