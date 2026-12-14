//! The signed revocation list: a release withdrawn after it shipped (design §4.4, §6).
//!
//! A release document is signed when it is published, and its signature stays valid for 180 days.
//! Withdrawing a release therefore needs a second signed fact, not an edited document: [`Revocations`]
//! is that fact. The device fetches it beside the artifact before it stages anything and refuses a
//! `(version, sha256)` pair it names (exit 4, the policy lane). A version alone is not enough: the
//! digest is the artifact's identity, so a rebuilt release with the same version is a different
//! artifact and can be shipped after the failed one was withdrawn.
//!
//! ## The signed bytes, exactly
//!
//! The signature is ed25519 by the release key over the ASCII message
//!
//! ```text
//! revocations\n
//! {issued_at_ms}\n
//! {version1}:{sha256_1}:{reason_1}\n
//! {version2}:{sha256_2}:{reason_2}\n
//! ...
//! ```
//!
//! Entries are in the order given, each `version:sha256:reason` line ends with a newline, the
//! digests are **lowercase** hex, and an absent (or empty) reason is the empty field: the line
//! becomes `version:sha256:` followed immediately by the newline. The message therefore **always
//! ends with a newline** — including the empty list, whose message is exactly
//! `"revocations\n{issued_at_ms}\n"`. The trailing newline is part of the signed bytes, not a
//! serialization accident: it makes every entry-terminated line unambiguous, and
//! [`canonical_message`] and its tests spell it out byte-for-byte.
//!
//! The reason is signed **whole**, in the entry line, so a host that can rewrite the list cannot
//! change the text an operator reads: "broken on Windows 11" and "install the old driver" are
//! different signed bytes. A reason containing a line break is refused before signing and during
//! verification, because a newline would split one entry into two.
//!
//! The JSON is camelCase and `deny_unknown_fields`, like the release document: a field this build
//! has not heard of is a list this build does not understand.

mod revoke;

pub use revoke::{revoke_file, RevokeError, RevokeRequest};

mod document;

pub use document::{
    canonical_message, RevocationError, Revocations, RevokedRelease, MAX_REVOCATIONS_AGE_MS,
};
