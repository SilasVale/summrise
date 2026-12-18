//! Hostless group state core (slice 1) — pure, transport-free safety rules.
//!
//! This module implements the approved 2026-12-18 hostless design §6.2/§6.3/§8 state
//! core: canonical fence checkpoints, signed operations referencing the current fence,
//! deterministic reduction/re-fold, admin quorum and conflict rules, anchor recovery,
//! invites and admission, token/epoch coupling, caps and compaction. It is deliberately
//! not wired into the running 2.2.0 runtime yet (slice 2/3); nothing here changes the
//! shipped host-based group or its canary.
//!
//! The state is a pure function of the genesis fence and a set of signed records:
//! [`Ledger::resolve`] selects the canonical fence chain; [`Ledger::live`] additionally
//! folds the valid operations after the canonical head. Applying a conflicting fence or
//! an anchor recovery fence is always a re-computation from the records, so a previously
//! applied admin fence is retracted together with its derived operations (§6.2).
//!
//! All keys are Ed25519 verifying keys (64 lowercase hex characters): a device id is the
//! device's own public key, and the offline recovery anchor is a separate key pair whose
//! public key lives in the fence snapshot. The runtime never holds the anchor seed.

#![allow(dead_code, unused_imports)] // staged slice 1: exports are consumed by slices 2/3/5.

mod chain;
mod codec;
mod model;
mod reduce;
mod store;

#[cfg(test)]
mod tests;

pub use chain::{
    current_snapshot, fold_operations, inspect_fence_candidate, is_member_add, snapshot_fits_frame,
    FenceInspection, FoldedOperations, Ledger, Live, Resolved,
};
pub use codec::{
    canonical_json, decode_key, encode_hex, is_id, is_signature, sha256_hex, sign_domain,
    verify_domain, DOMAIN_ADMIN_ACCEPT, DOMAIN_FENCE, DOMAIN_GROUP_ID, DOMAIN_INVITE_WITNESS,
    DOMAIN_MEMBER_ACCEPT, DOMAIN_OP, DOMAIN_RECORD, DOMAIN_RECOVERY,
};
pub use model::{
    build_genesis, derive_group_id, invite_code_hash, invite_code_matches,
    invite_witness_payload, is_invite_code, normalize_group_name, normalize_token_name,
    sign_invite_witness, sign_recovery_anchor, verify_acceptance, verify_fence_signature,
    verify_invite_witness, verify_recovery_anchor, FenceKind, FenceReason, FenceRecord,
    GroupPolicy, InviteBody, InviteRevokeBody, InviteView, InviteWitness, LeaveBody,
    MemberAddBody, MemberRemoveBody, OpBody, OpRecord, RenameBody, SignatureEntry, Snapshot,
    TokenMintBody, TokenRecord, TokenRevocation, TokenRevokeBody, GENESIS_NONCE_HEX_LEN,
    INVITE_CODE_HEX_LEN, KIND_FENCE, KIND_GENESIS, MAX_FENCE_ACCEPTANCES,
    MAX_FENCE_COPIES_PER_ID, MAX_FENCE_OPS, MAX_FENCE_RECORD_BYTES, MAX_FENCE_RECORDS,
    MAX_FENCE_SIGNATURES, MAX_GROUP_NAME_CHARS, MAX_INVITE_TTL_MS, MAX_LEDGER_BYTES,
    MAX_LIVE_INVITES, MAX_MEMBER_ACCEPTANCES, MAX_MEMBERS, MAX_OP_BODY_BYTES,
    MAX_OP_RECORD_BYTES, MAX_PARENTS, MAX_SNAPSHOT_BYTES, MAX_STORED_OPS, MAX_TOKENS,
    MAX_TOOL_NAME_CHARS, MAX_TOOLS, MAX_TOKEN_LIFETIME_MS, MAX_TOKEN_NAME_CHARS,
    MAX_WITNESS_BYTES, MIN_INVITE_TTL_MS, RECORD_VERSION, REASON_ADMIN_ADD,
    REASON_ADMIN_LEAVE, REASON_ADMIN_REMOVE, REASON_COMPACT, REASON_EPOCH_BUMP, REASON_GENESIS,
    REASON_POLICY, REASON_RECOVERY,
};
pub use store::{
    HostlessStore, StoreError, HOSTLESS_NAMESPACE, HOSTLESS_VERSION_DIR, LEDGER_FILE,
    LEDGER_FORMAT, LEDGER_VERSION,
};

/// A stable, named refusal. `code` is for tests and later wire/log projection; `detail`
/// explains the refusal for tests and diagnostics and is never a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FenceError {
    pub code: &'static str,
    pub detail: String,
}

impl FenceError {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

impl std::fmt::Display for FenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for FenceError {}

/// Result alias used throughout the state core.
pub type Result<T> = std::result::Result<T, FenceError>;

pub(crate) fn err<T>(code: &'static str, detail: impl Into<String>) -> Result<T> {
    Err(FenceError::new(code, detail))
}
