//! The STUN socket drivers: asking a reflector what this socket looks like.
//!
//! [`query`] is the async form, and [`query_blocking`] is the form a caller
//! uses when it must ask **before** handing the socket to another owner
//! (quinn's endpoint). Both send the request on the caller's socket and leave
//! it with the caller: the reflector must be asked on the **same socket** the
//! punch uses, because that is the NAT mapping whose public port the answer
//! names.
//!
//! The two drivers live in `blocking.rs` and `tokio.rs`; this module
//! re-exports them, so `stun::query` and `stun::query_blocking` keep
//! their paths.
//!
//! Visibility note (a pure move from `stun.rs`): [`StunError`](super::StunError)
//! lives in `stun/error.rs` and is re-exported by the parent module, the
//! shared error vocabulary of the codec and the drivers alike. The query
//! tests move with the drivers.

mod blocking;
mod tokio;

pub use blocking::query_blocking;
pub use tokio::query;
