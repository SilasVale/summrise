//! The transaction tests, one file per cluster.

use super::*;
use crate::session::{Goal, Holder, HolderKind};

mod bounds;
mod limits;
mod record;

fn holder(kind: HolderKind, token_id: Option<&str>) -> Holder {
    Holder {
        kind,
        token_id: token_id.map(str::to_owned),
    }
}

fn session(id: &str) -> SessionRef {
    SessionRef::new(id)
}

fn open(id: &str, by: Holder, on: Option<SessionRef>, at_ms: i64) -> Txn {
    Txn::open(
        TxnId::new(id),
        "verify the suite",
        by,
        on,
        at_ms,
        None,
        None,
    )
    .expect("a purpose is one line")
}
