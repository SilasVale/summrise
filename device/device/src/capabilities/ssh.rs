//! SSH sessions (design §4.5): a remote shell with a pinned host key.
//!
//! The connection's trust is the host key, and it is pinned: the first connection to a
//! `host:port` records the key's SHA-256 fingerprint in `<data>/known_hosts.json` and proceeds
//! (trust on first use); every later connection must present the same key. A changed key is
//! **never** accepted automatically — it is a typed refusal naming the host and both fingerprints,
//! raised during the key exchange, before any credential is sent. A caller that already knows the
//! fingerprint can pass it as `host_key`; the pin is then compared instead of recorded, and a
//! mismatch is refused before authentication.
//!
//! The store is read and written under one lock, so two first-time connections cannot lose one
//! another's entry to a read-modify-write. A store that exists but cannot be parsed fails closed:
//! a half-written file must not silently become an empty trust table, because that would re-open
//! the window a changed key was refused to close.

mod connect;
mod handler;
mod key;
mod known_hosts;
mod session;
mod types;

pub use connect::{connect, open, open_forward};
pub use handler::ClientHandler;
pub use known_hosts::KnownHosts;
#[cfg(test)]
pub use session::SshReader;
pub use session::SshSession;
pub use types::{Auth, SshError};

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod tests;
