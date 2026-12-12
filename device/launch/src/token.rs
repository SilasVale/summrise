//! The install token: mint once, keep forever.
//!
//! Extracted from `lib.rs` (ninth split cut): the installer mints `<data>/token` the first time and
//! never rewrites it; [`token_action`] is the pure decision and [`token_text`] the exact contents.
//! Every public item is re-exported from the crate root, so public paths are unchanged.

use crate::{hex_encode, TOKEN_BYTES};

/// What the installer should do with `<data>/token`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenAction {
    /// The file is absent: mint 32 random bytes, hex + newline, and protect its DACL.
    Create,
    /// The file exists: leave its bytes and ACL untouched (an operator may have rotated it).
    Keep,
}

/// The mint-once decision. It is a pure function so the idempotence rule is testable without an
/// elevated installer; the Windows half owns the CSPRNG and the DACL.
pub fn token_action(exists: bool) -> TokenAction {
    if exists {
        TokenAction::Keep
    } else {
        TokenAction::Create
    }
}

/// The token file's exact contents: 32 random bytes as 64 lower-hex characters and a newline.
pub fn token_text(bytes: &[u8; TOKEN_BYTES]) -> String {
    format!("{}\n", hex_encode(bytes))
}
