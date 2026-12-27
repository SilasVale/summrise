//! Record, snapshot and operation model for the hostless group state core.

use std::collections::BTreeSet;

use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::codec::{
    canonical_json, decode_key, encode_hex, is_id, is_signature, record_id_for, sha256_hex,
    sign_domain, signing_input, verify_domain, DOMAIN_ADMIN_ACCEPT, DOMAIN_FENCE, DOMAIN_GROUP_ID,
    DOMAIN_INVITE_WITNESS, DOMAIN_MEMBER_ACCEPT, DOMAIN_OP, DOMAIN_RECOVERY,
};
use super::{err, FenceError, Result};

pub const RECORD_VERSION: u8 = 1;
/// Maximum member devices in a group (operator decision 2026-12-18).
pub const MAX_MEMBERS: usize = 16;
/// Maximum live (unused, unrevoked, unexpired) invites in one fence context.
pub const MAX_LIVE_INVITES: usize = 16;
/// Maximum active tokens plus revocation tombstones in one snapshot.
pub const MAX_TOKENS: usize = 64;
/// Maximum canonical snapshot size: one 1 MiB mesh frame.
pub const MAX_SNAPSHOT_BYTES: usize = 1024 * 1024;
pub const MAX_GROUP_NAME_CHARS: usize = 64;
pub const MAX_TOKEN_NAME_CHARS: usize = 80;
pub const MAX_TOOL_NAME_CHARS: usize = 128;
pub const MAX_TOOLS: usize = 128;
pub const MAX_PARENTS: usize = 64;
pub const MAX_FENCE_OPS: usize = 256;
pub const MIN_INVITE_TTL_MS: u64 = 60_000;
pub const MAX_INVITE_TTL_MS: u64 = 3_600_000;
pub const MAX_TOKEN_LIFETIME_MS: u64 = 365 * 24 * 60 * 60 * 1000;
/// Invite codes are 128-bit random values rendered as 32 lowercase hex characters.
pub const INVITE_CODE_HEX_LEN: usize = 32;
/// A genesis nonce is 32 random bytes rendered as 64 lowercase hex characters.
pub const GENESIS_NONCE_HEX_LEN: usize = 64;
/// Maximum admin signatures counted in one fence/candidate copy.
pub const MAX_FENCE_SIGNATURES: usize = MAX_MEMBERS;
/// Maximum admin-acceptance entries in one fence.
pub const MAX_FENCE_ACCEPTANCES: usize = MAX_MEMBERS;
/// Maximum member-acceptance entries in one recovery fence.
pub const MAX_MEMBER_ACCEPTANCES: usize = MAX_MEMBERS;
/// Maximum serialized size of one stored/transported fence record (2 MiB).
pub const MAX_FENCE_RECORD_BYTES: usize = 2 * 1024 * 1024;
/// Maximum serialized size of one operation record (64 KiB).
pub const MAX_OP_RECORD_BYTES: usize = 64 * 1024;
/// Maximum serialized size of one operation payload (32 KiB).
pub const MAX_OP_BODY_BYTES: usize = 32 * 1024;
/// Maximum stored non-genesis fence copies (all ids, all signature copies).
pub const MAX_FENCE_RECORDS: usize = 512;
/// Maximum stored signature copies of one fence record id.
pub const MAX_FENCE_COPIES_PER_ID: usize = 8;
/// Maximum stored operations in one ledger.
pub const MAX_STORED_OPS: usize = 1024;
/// Maximum serialized size of the whole persisted ledger document (8 MiB).
pub const MAX_LEDGER_BYTES: usize = 8 * 1024 * 1024;
/// Maximum serialized size of an invite witness signature (128-hex signature + 64-hex signer).
pub const MAX_WITNESS_BYTES: usize = 1024;

pub const KIND_GENESIS: &str = "genesis";
pub const KIND_FENCE: &str = "fence";
pub const REASON_GENESIS: &str = "genesis";
pub const REASON_ADMIN_ADD: &str = "admin_add";
pub const REASON_ADMIN_REMOVE: &str = "admin_remove";
pub const REASON_ADMIN_LEAVE: &str = "admin_leave";
pub const REASON_POLICY: &str = "policy";
pub const REASON_EPOCH_BUMP: &str = "epoch_bump";
pub const REASON_COMPACT: &str = "compact";
pub const REASON_RECOVERY: &str = "recovery";

/// The group policy carried by every snapshot. Caps are constants; policy changes are
/// fence-level and always bump the token epoch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupPolicy {
    pub allow_member_destructive: bool,
    pub invite_ttl_ms: u64,
}

impl Default for GroupPolicy {
    fn default() -> Self {
        Self {
            // Opt-in: a member's page may not run destructive tools on another machine unless
            // a group admin turns this on explicitly. The page bridge is a read-only
            // observation window by default; fleet tokens keep their own per-token consent.
            allow_member_destructive: false,
            invite_ttl_ms: 600_000,
        }
    }
}

impl GroupPolicy {
    pub fn validate(&self) -> Result<()> {
        if !(MIN_INVITE_TTL_MS..=MAX_INVITE_TTL_MS).contains(&self.invite_ttl_ms) {
            return err(
                "invalid_policy",
                "invite_ttl_ms must be between 60 s and 1 h",
            );
        }
        Ok(())
    }
}

/// One active AI-client token. The plaintext bearer is never replicated; only its
/// SHA-256 hash and metadata are.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenRecord {
    pub id: String,
    pub name: String,
    pub token_hash: String,
    pub device_ids: Vec<String>,
    pub tools: Vec<String>,
    pub allow_destructive: bool,
    pub expires_at_ms: Option<u64>,
    pub issuer: String,
    pub epoch: u64,
}

/// A revoked token's tombstone (id + hash), monotonic and never revived by replay.
///
/// `expires_at_ms` is copied from the revoked token: while it is `None` (never expires) or
/// in the future the tombstone is kept by compaction and refuses a re-mint of the same
/// `(token_id, token_hash)`; an expired tombstone may be pruned by a `compact` fence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenRevocation {
    pub token_id: String,
    pub token_hash: String,
    pub expires_at_ms: Option<u64>,
}

/// A complete post-fence group state snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub name: String,
    pub members: Vec<String>,
    pub admins: Vec<String>,
    pub epoch: u64,
    pub anchor_pubkey: String,
    pub policy: GroupPolicy,
    pub tokens: Vec<TokenRecord>,
    pub revocations: Vec<TokenRevocation>,
}

impl Snapshot {
    /// Shape/invariant validation that does not depend on a previous fence.
    pub fn validate_shape(&self) -> Result<()> {
        if normalize_group_name(&self.name).as_deref() != Some(self.name.as_str()) {
            return err(
                "invalid_group_name",
                "snapshot name must already be trimmed and valid",
            );
        }
        validate_id_list("members", &self.members, false, MAX_MEMBERS)?;
        validate_id_list("admins", &self.admins, false, MAX_MEMBERS)?;
        let members: BTreeSet<&str> = self.members.iter().map(String::as_str).collect();
        for admin in &self.admins {
            if !members.contains(admin.as_str()) {
                return err("admin_not_member", "every admin must be a member");
            }
        }
        if self.epoch == 0 {
            return err("invalid_epoch", "epoch starts at 1");
        }
        if decode_key(&self.anchor_pubkey).is_none() {
            return err("invalid_anchor_key", "anchor_pubkey must be an Ed25519 key");
        }
        if members.contains(self.anchor_pubkey.as_str()) {
            return err(
                "anchor_key_collision",
                "anchor_pubkey must be a separate offline key, not a member device key",
            );
        }
        self.policy.validate()?;

        if self.tokens.len().saturating_add(self.revocations.len()) > MAX_TOKENS {
            return err("cap_exceeded", "more than 64 active tokens/revocations");
        }
        validate_sorted_token_ids(&self.tokens)?;
        validate_sorted_revocations(&self.revocations)?;

        let mut token_ids = BTreeSet::new();
        let mut token_hashes = BTreeSet::new();
        for token in &self.tokens {
            validate_token_record(token, self.epoch)?;
            for device in &token.device_ids {
                if !members.contains(device.as_str()) {
                    return err(
                        "token_scope_not_member",
                        "an active token may scope only current members",
                    );
                }
            }
            if !token_ids.insert(token.id.as_str()) {
                return err("duplicate_token_id", "duplicate active token id");
            }
            if !token_hashes.insert(token.token_hash.as_str()) {
                return err("duplicate_token_hash", "duplicate token hash");
            }
        }
        for revocation in &self.revocations {
            if !is_id(&revocation.token_id) || !is_id(&revocation.token_hash) {
                return err("invalid_revocation", "revocation ids must be 64-hex");
            }
            if revocation.expires_at_ms == Some(0) {
                return err("invalid_revocation", "revocation expiry must be positive");
            }
            if !token_ids.insert(revocation.token_id.as_str()) {
                return err("duplicate_token_id", "token is both active and revoked");
            }
            if !token_hashes.insert(revocation.token_hash.as_str()) {
                return err(
                    "duplicate_token_hash",
                    "token hashes must be unique across active and revoked records",
                );
            }
        }
        let bytes = canonical_json(
            &serde_json::to_value(self)
                .map_err(|error| FenceError::new("snapshot_encode", error.to_string()))?,
        )?;
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return err("cap_exceeded", "snapshot exceeds 1 MiB");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignatureEntry {
    pub signer: String,
    pub sig: String,
}

impl SignatureEntry {
    pub fn sign(key: &SigningKey, domain: &str, payload: &[u8]) -> Self {
        let signer = encode_hex(&key.verifying_key().to_bytes());
        Self {
            signer,
            sig: sign_domain(key, domain, payload),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FenceKind {
    Genesis,
    Fence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FenceReason {
    Genesis,
    AdminAdd,
    AdminRemove,
    AdminLeave,
    Policy,
    EpochBump,
    Compact,
    Recovery,
}

/// A signed fence record: either the unique genesis at generation 0 or an authority
/// checkpoint extending the canonical head. Signatures are outside the record id.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FenceRecord {
    pub v: u8,
    pub kind: FenceKind,
    pub group_id: String,
    pub generation: u64,
    pub prev_fence: Option<String>,
    pub reason: FenceReason,
    pub as_of_ms: u64,
    /// Random 32-byte nonce (64 lowercase hex) carried by genesis only; it makes two
    /// creates with the same device/name/second distinct and is covered by the record id.
    pub genesis_nonce: Option<String>,
    pub snapshot: Snapshot,
    pub ops: Vec<String>,
    pub signatures: Vec<SignatureEntry>,
    pub admin_acceptances: Vec<SignatureEntry>,
    pub member_acceptances: Vec<SignatureEntry>,
    pub anchor_sig: Option<String>,
    pub id: String,
}

#[derive(Serialize)]
struct FenceUnsigned<'a> {
    v: u8,
    kind: FenceKind,
    group_id: &'a str,
    generation: u64,
    prev_fence: &'a Option<String>,
    reason: FenceReason,
    as_of_ms: u64,
    genesis_nonce: &'a Option<String>,
    snapshot: &'a Snapshot,
    ops: &'a [String],
}

/// Canonical unsigned genesis body used for group-id derivation: the genesis record
/// without `group_id` (the derived value) and without signatures/id.
#[derive(Serialize)]
struct GenesisBody<'a> {
    v: u8,
    kind: FenceKind,
    generation: u64,
    prev_fence: &'a Option<String>,
    reason: FenceReason,
    as_of_ms: u64,
    genesis_nonce: &'a Option<String>,
    snapshot: &'a Snapshot,
    ops: &'a [String],
}

impl FenceRecord {
    fn unsigned_value(&self) -> Result<Value> {
        serde_json::to_value(FenceUnsigned {
            v: self.v,
            kind: self.kind,
            group_id: &self.group_id,
            generation: self.generation,
            prev_fence: &self.prev_fence,
            reason: self.reason,
            as_of_ms: self.as_of_ms,
            genesis_nonce: &self.genesis_nonce,
            snapshot: &self.snapshot,
            ops: &self.ops,
        })
        .map_err(|error| FenceError::new("fence_encode", error.to_string()))
    }

    fn genesis_body_value(&self) -> Result<Value> {
        serde_json::to_value(GenesisBody {
            v: self.v,
            kind: self.kind,
            generation: self.generation,
            prev_fence: &self.prev_fence,
            reason: self.reason,
            as_of_ms: self.as_of_ms,
            genesis_nonce: &self.genesis_nonce,
            snapshot: &self.snapshot,
            ops: &self.ops,
        })
        .map_err(|error| FenceError::new("genesis_encode", error.to_string()))
    }

    /// Derive the group id of this genesis: SHA-256(DOMAIN_GROUP_ID || 0x00 || canonical
    /// unsigned genesis body without `group_id`). Only meaningful for a genesis record.
    pub fn derive_group_id(&self) -> Result<String> {
        let bytes = canonical_json(&self.genesis_body_value()?)?;
        Ok(sha256_hex(&signing_input(DOMAIN_GROUP_ID, &bytes)))
    }

    /// Record id of this fence, independent of its signatures.
    pub fn compute_id(&self) -> Result<String> {
        record_id_for(&self.unsigned_value()?)
    }

    /// The unsigned fence bytes signed by admin quorum, acceptances and the anchor.
    pub fn signing_payload(&self) -> Result<Vec<u8>> {
        canonical_json(&self.unsigned_value()?)
    }

    /// Verify the record envelope: size, ids, shapes and signature-list shape (not quorum).
    pub fn verify_envelope(&self) -> Result<()> {
        self.verify_envelope_shape(false)
    }

    /// Envelope validation with an optional recovery anchor signature (candidate
    /// inspection allows a recovery body before the offline anchor signs).
    pub(crate) fn verify_envelope_shape(&self, allow_missing_recovery_anchor: bool) -> Result<()> {
        let bytes = serde_json::to_vec(self)
            .map_err(|error| FenceError::new("fence_encode", error.to_string()))?;
        if bytes.len() > MAX_FENCE_RECORD_BYTES {
            return err(
                "cap_exceeded",
                format!("fence record exceeds {MAX_FENCE_RECORD_BYTES} bytes"),
            );
        }
        if self.v != RECORD_VERSION {
            return err("unsupported_version", "fence version must be 1");
        }
        if !is_id(&self.group_id) {
            return err("invalid_group_id", "group_id must be 64-hex");
        }
        match (
            self.kind,
            self.generation,
            self.prev_fence.as_deref(),
            self.reason,
        ) {
            (FenceKind::Genesis, 0, None, FenceReason::Genesis) => {
                if !self.ops.is_empty() {
                    return err("invalid_genesis", "genesis carries no operations");
                }
                if self.anchor_sig.is_some() {
                    return err("invalid_genesis", "genesis carries no anchor signature");
                }
                if !self.admin_acceptances.is_empty() || !self.member_acceptances.is_empty() {
                    return err("invalid_genesis", "genesis carries no acceptances");
                }
                if !self.genesis_nonce.as_deref().is_some_and(is_id) {
                    return err(
                        "invalid_genesis_nonce",
                        "genesis requires a 64-hex random nonce",
                    );
                }
                if self.derive_group_id()? != self.group_id {
                    return err(
                        "bad_group_id",
                        "group_id is not derived from the canonical genesis body and nonce",
                    );
                }
            }
            (FenceKind::Fence, generation, Some(previous), reason)
                if generation >= 1 && reason != FenceReason::Genesis =>
            {
                if self.genesis_nonce.is_some() {
                    return err("unexpected_genesis_nonce", "only genesis carries a nonce");
                }
                if !is_id(previous) {
                    return err("invalid_prev_fence", "prev_fence must be a 64-hex id");
                }
                if reason == FenceReason::Recovery
                    && self.anchor_sig.is_none()
                    && !allow_missing_recovery_anchor
                {
                    return err("invalid_recovery", "recovery requires an anchor signature");
                }
                if reason != FenceReason::Recovery && self.anchor_sig.is_some() {
                    return err(
                        "unexpected_anchor_sig",
                        "only a recovery fence carries an anchor signature",
                    );
                }
            }
            _ => {
                return err(
                    "invalid_fence_shape",
                    "kind, generation, prev_fence and reason disagree",
                );
            }
        }
        if self.as_of_ms == 0 {
            return err("invalid_timestamp", "as_of_ms must be positive");
        }
        if self.ops.len() > MAX_FENCE_OPS {
            return err("cap_exceeded", "too many operations in one fence");
        }
        validate_sorted_id_list("fence ops", &self.ops)?;
        self.snapshot.validate_shape()?;
        validate_signature_list("signatures", &self.signatures, MAX_FENCE_SIGNATURES)?;
        validate_signature_list(
            "admin acceptances",
            &self.admin_acceptances,
            MAX_FENCE_ACCEPTANCES,
        )?;
        validate_signature_list(
            "member acceptances",
            &self.member_acceptances,
            MAX_MEMBER_ACCEPTANCES,
        )?;
        if let Some(signature) = &self.anchor_sig {
            if !is_signature(signature) {
                return err("invalid_signature", "anchor signature must be 128-hex");
            }
        }
        if !self.member_acceptances.is_empty() && self.reason != FenceReason::Recovery {
            return err(
                "unexpected_acceptance",
                "member acceptances are carried by recovery fences only",
            );
        }
        if self.compute_id()? != self.id {
            return err(
                "bad_record_id",
                "fence id does not match its unsigned content",
            );
        }
        Ok(())
    }
}

/// An operation record referencing the current fence.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpRecord {
    pub v: u8,
    pub group_id: String,
    pub author: String,
    pub fence_id: String,
    pub parents: Vec<String>,
    pub payload: Value,
    pub sig: String,
    pub id: String,
}

impl OpRecord {
    fn unsigned_value(&self) -> Value {
        json!({
            "v": self.v,
            "group_id": self.group_id,
            "author": self.author,
            "fence_id": self.fence_id,
            "parents": self.parents,
            "payload": self.payload,
        })
    }

    pub fn compute_id(&self) -> Result<String> {
        record_id_for(&self.unsigned_value())
    }

    pub fn signing_payload(&self) -> Result<Vec<u8>> {
        canonical_json(&self.unsigned_value())
    }

    /// Sign a new operation. `parents` are sorted and de-duplicated; the payload must be
    /// a JSON object whose `kind` names one of the operation bodies.
    pub fn sign(
        key: &SigningKey,
        group_id: &str,
        fence_id: &str,
        parents: &[String],
        payload: Value,
    ) -> Result<Self> {
        if !is_id(group_id) || !is_id(fence_id) {
            return err("invalid_reference", "group_id and fence_id must be 64-hex");
        }
        if payload.as_object().is_none() {
            return err("invalid_op_body", "op payload must be an object");
        }
        inspect_op_body(&payload)?;
        let mut sorted_parents = parents.to_vec();
        sorted_parents.sort();
        if sorted_parents.len() > MAX_PARENTS {
            return err("cap_exceeded", "too many causal parents");
        }
        if sorted_parents.windows(2).any(|pair| pair[0] == pair[1]) {
            return err("duplicate_parent", "parents must be unique");
        }
        let author = encode_hex(&key.verifying_key().to_bytes());
        let mut record = Self {
            v: RECORD_VERSION,
            group_id: group_id.to_owned(),
            author,
            fence_id: fence_id.to_owned(),
            parents: sorted_parents,
            payload,
            sig: String::new(),
            id: String::new(),
        };
        record.id = record.compute_id()?;
        record.sig = sign_domain(key, DOMAIN_OP, &record.signing_payload()?);
        record.verify_envelope()?;
        Ok(record)
    }

    /// Verify id, author signature and payload shape. State-dependent validity is
    /// checked by the reducer.
    pub fn verify_envelope(&self) -> Result<()> {
        let bytes = serde_json::to_vec(self)
            .map_err(|error| FenceError::new("op_encode", error.to_string()))?;
        if bytes.len() > MAX_OP_RECORD_BYTES {
            return err(
                "cap_exceeded",
                format!("operation record exceeds {MAX_OP_RECORD_BYTES} bytes"),
            );
        }
        if self.v != RECORD_VERSION {
            return err("unsupported_version", "operation version must be 1");
        }
        if !is_id(&self.group_id) {
            return err("invalid_group_id", "group_id must be 64-hex");
        }
        if !is_id(&self.author) || decode_key(&self.author).is_none() {
            return err(
                "invalid_author",
                "author must be a 64-hex Ed25519 device key",
            );
        }
        if !is_id(&self.fence_id) {
            return err("invalid_fence_id", "fence_id must be 64-hex");
        }
        if !is_signature(&self.sig) {
            return err("invalid_signature", "operation signature must be 128-hex");
        }
        if !is_id(&self.id) {
            return err("invalid_record_id", "operation id must be 64-hex");
        }
        validate_sorted_id_list("parents", &self.parents)?;
        if self.parents.len() > MAX_PARENTS {
            return err("cap_exceeded", "too many causal parents");
        }
        if self.parents.iter().any(|parent| parent == &self.id) {
            return err("invalid_parent", "an operation cannot parent itself");
        }
        if self.payload.as_object().is_none() {
            return err("invalid_op_body", "op payload must be an object");
        }
        let payload_bytes = serde_json::to_vec(&self.payload)
            .map_err(|error| FenceError::new("op_encode", error.to_string()))?;
        if payload_bytes.len() > MAX_OP_BODY_BYTES {
            return err(
                "cap_exceeded",
                format!("operation payload exceeds {MAX_OP_BODY_BYTES} bytes"),
            );
        }
        inspect_op_body(&self.payload)?;
        if self.compute_id()? != self.id {
            return err(
                "bad_record_id",
                "operation id does not match its unsigned content",
            );
        }
        let payload = self.signing_payload()?;
        if !verify_domain(&self.author, &self.sig, DOMAIN_OP, &payload) {
            return err(
                "bad_signature",
                "operation author signature does not verify",
            );
        }
        Ok(())
    }
}

/// Operation kinds and their strict bodies. Unknown fields are refused.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteBody {
    pub kind: String,
    pub code_hash: String,
    pub expires_at_ms: u64,
    pub target_device_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteRevokeBody {
    pub kind: String,
    pub invite_id: String,
}

/// Admin-issued invite witness: a current admin attests that it verified the one-time
/// invite code for `device_id` against the invite's replicated code hash. The raw invite
/// code never enters a replicated operation, the ledger or the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InviteWitness {
    pub signer: String,
    pub sig: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberAddBody {
    pub kind: String,
    pub invite_id: String,
    pub witness: InviteWitness,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberRemoveBody {
    pub kind: String,
    pub device_id: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaveBody {
    pub kind: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenMintBody {
    pub kind: String,
    pub token_id: String,
    pub name: String,
    pub token_hash: String,
    pub device_ids: Vec<String>,
    pub tools: Vec<String>,
    pub allow_destructive: bool,
    pub expires_at_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenRevokeBody {
    pub kind: String,
    pub token_id: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameBody {
    pub kind: String,
    pub name: String,
}

/// A parsed operation body.
#[derive(Clone, Debug)]
pub enum OpBody {
    Invite(InviteBody),
    InviteRevoke(InviteRevokeBody),
    MemberAdd(MemberAddBody),
    MemberRemove(MemberRemoveBody),
    Leave(LeaveBody),
    TokenMint(TokenMintBody),
    TokenRevoke(TokenRevokeBody),
    Rename(RenameBody),
    /// An unknown future operation kind: retained/envelope-checked and ignored by the
    /// reducer so a mixed-version group can forward records it does not understand
    /// (design §6.1). Known kinds and their fields stay strict.
    Unknown,
}

/// Parse and strictly validate the shape, field lengths and identifiers of an operation
/// payload. Unknown future kinds are accepted as [`OpBody::Unknown`].
pub fn inspect_op_body(payload: &Value) -> Result<OpBody> {
    let kind = payload
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| FenceError::new("invalid_op_body", "payload needs a string `kind`"))?;
    match kind {
        "invite" => {
            let body: InviteBody = decode_body(payload)?;
            expect_kind(&body.kind, "invite")?;
            if !is_id(&body.code_hash) {
                return err("invalid_invite", "invite code_hash must be 64-hex");
            }
            if body.expires_at_ms == 0 {
                return err("invalid_invite", "invite expiry must be positive");
            }
            if let Some(target) = &body.target_device_id {
                if !is_id(target) || decode_key(target).is_none() {
                    return err("invalid_invite", "invite target must be a device key");
                }
            }
            Ok(OpBody::Invite(body))
        }
        "invite_revoke" => {
            let body: InviteRevokeBody = decode_body(payload)?;
            expect_kind(&body.kind, "invite_revoke")?;
            if !is_id(&body.invite_id) {
                return err("invalid_invite", "invite_id must be 64-hex");
            }
            Ok(OpBody::InviteRevoke(body))
        }
        "member_add" => {
            let body: MemberAddBody = decode_body(payload)?;
            expect_kind(&body.kind, "member_add")?;
            if !is_id(&body.invite_id) {
                return err("invalid_invite", "invite_id must be 64-hex");
            }
            if !is_id(&body.witness.signer)
                || decode_key(&body.witness.signer).is_none()
                || !is_signature(&body.witness.sig)
            {
                return err(
                    "invalid_witness",
                    "witness needs a 64-hex admin signer and a 128-hex signature",
                );
            }
            Ok(OpBody::MemberAdd(body))
        }
        "member_remove" => {
            let body: MemberRemoveBody = decode_body(payload)?;
            expect_kind(&body.kind, "member_remove")?;
            if !is_id(&body.device_id) || decode_key(&body.device_id).is_none() {
                return err("invalid_device", "device_id must be a 64-hex device key");
            }
            Ok(OpBody::MemberRemove(body))
        }
        "leave" => {
            let body: LeaveBody = decode_body(payload)?;
            expect_kind(&body.kind, "leave")?;
            Ok(OpBody::Leave(body))
        }
        "token_mint" => {
            let body: TokenMintBody = decode_body(payload)?;
            expect_kind(&body.kind, "token_mint")?;
            validate_token_mint_body(&body)?;
            Ok(OpBody::TokenMint(body))
        }
        "token_revoke" => {
            let body: TokenRevokeBody = decode_body(payload)?;
            expect_kind(&body.kind, "token_revoke")?;
            if !is_id(&body.token_id) {
                return err("invalid_token", "token_id must be 64-hex");
            }
            Ok(OpBody::TokenRevoke(body))
        }
        "rename" => {
            let body: RenameBody = decode_body(payload)?;
            expect_kind(&body.kind, "rename")?;
            if normalize_group_name(&body.name).is_none() {
                return err("invalid_group_name", "rename name is empty or too long");
            }
            Ok(OpBody::Rename(body))
        }
        _ => Ok(OpBody::Unknown),
    }
}

fn decode_body<T: for<'de> Deserialize<'de>>(payload: &Value) -> Result<T> {
    serde_json::from_value(payload.clone())
        .map_err(|error| FenceError::new("invalid_op_body", error.to_string()))
}

fn expect_kind(found: &str, expected: &str) -> Result<()> {
    if found == expected {
        Ok(())
    } else {
        err("invalid_op_body", "payload kind disagrees with its body")
    }
}

/// Live view of one invite in the current fence context (invites never enter a snapshot).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteView {
    pub id: String,
    pub issuer: String,
    pub code_hash: String,
    pub expires_at_ms: u64,
    pub target_device_id: Option<String>,
    /// The winning applied `member.add` that used the invite.
    pub used_by: Option<String>,
    /// The witness-verified `member.add` attempt that consumed the invite, even if that
    /// attempt was rejected for another reason (so the invite can never be redeemed).
    pub consumed_by: Option<String>,
    pub consumed_reason: Option<String>,
    pub revoked: bool,
}

impl InviteView {
    /// Whether the invite can still admit a device: unused, unconsumed, unrevoked and
    /// unexpired at `now_ms`.
    pub fn is_live(&self, now_ms: u64) -> bool {
        self.used_by.is_none()
            && self.consumed_by.is_none()
            && !self.revoked
            && self.expires_at_ms > now_ms
    }
}

/// Trim, bound and reject control characters in a group name.
pub fn normalize_group_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_GROUP_NAME_CHARS {
        return None;
    }
    if trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Trim, bound and reject control characters in a token name.
pub fn normalize_token_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_TOKEN_NAME_CHARS {
        return None;
    }
    if trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.to_owned())
}

fn valid_tool_name(tool: &str) -> bool {
    !tool.is_empty()
        && tool.chars().count() <= MAX_TOOL_NAME_CHARS
        && !tool.chars().any(|c| c.is_control() || c.is_whitespace())
        && !tool.contains('*')
}

/// Whether `code` is a well-formed 128-bit invite code: 32 lowercase hex chars.
pub fn is_invite_code(code: &str) -> bool {
    code.len() == INVITE_CODE_HEX_LEN
        && code
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// The replicated invite hash: SHA-256 of the code string's bytes.
pub fn invite_code_hash(code: &str) -> String {
    sha256_hex(code.as_bytes())
}

/// Whether a presented code is a well-formed invite code matching the replicated hash.
pub fn invite_code_matches(code: &str, code_hash: &str) -> bool {
    is_invite_code(code) && invite_code_hash(code) == code_hash
}

/// Canonical payload bound by an invite witness (no raw invite code).
pub fn invite_witness_payload(
    group_id: &str,
    fence_id: &str,
    invite_id: &str,
    code_hash: &str,
    device_id: &str,
) -> Result<Vec<u8>> {
    canonical_json(&json!({
        "v": RECORD_VERSION,
        "kind": "invite_witness",
        "group_id": group_id,
        "fence_id": fence_id,
        "invite_id": invite_id,
        "code_hash": code_hash,
        "device_id": device_id,
    }))
}

/// Sign an invite witness as a current admin after verifying the presented code against
/// the replicate invite's `code_hash`. The joining device embeds this in `member.add`.
pub fn sign_invite_witness(
    admin_key: &SigningKey,
    group_id: &str,
    fence_id: &str,
    invite_id: &str,
    code_hash: &str,
    device_id: &str,
) -> Result<InviteWitness> {
    if !is_id(group_id)
        || !is_id(fence_id)
        || !is_id(invite_id)
        || !is_id(code_hash)
        || !is_id(device_id)
    {
        return err(
            "invalid_witness",
            "witness group, fence, invite, code hash and device must be 64-hex",
        );
    }
    let payload = invite_witness_payload(group_id, fence_id, invite_id, code_hash, device_id)?;
    Ok(InviteWitness {
        signer: encode_hex(&admin_key.verifying_key().to_bytes()),
        sig: sign_domain(admin_key, DOMAIN_INVITE_WITNESS, &payload),
    })
}

/// Verify an invite witness's admin signature and bindings (signer authorization against
/// the current admin set is checked by the reducer).
pub fn verify_invite_witness(
    witness: &InviteWitness,
    group_id: &str,
    fence_id: &str,
    invite_id: &str,
    code_hash: &str,
    device_id: &str,
) -> bool {
    let Ok(payload) = invite_witness_payload(group_id, fence_id, invite_id, code_hash, device_id)
    else {
        return false;
    };
    verify_domain(
        &witness.signer,
        &witness.sig,
        DOMAIN_INVITE_WITNESS,
        &payload,
    )
}

pub(crate) fn validate_id_list(
    field: &str,
    ids: &[String],
    allow_empty: bool,
    max: usize,
) -> Result<()> {
    if !allow_empty && ids.is_empty() {
        return err("invalid_list", format!("{field} must not be empty"));
    }
    if ids.len() > max {
        return err("cap_exceeded", format!("{field} exceeds {max}"));
    }
    validate_key_list(field, ids)
}

/// Validate a sorted, unique list of Ed25519 device keys (not just 64-hex strings).
pub(crate) fn validate_key_list(field: &str, ids: &[String]) -> Result<()> {
    let mut previous: Option<&str> = None;
    for id in ids {
        if !is_id(id) || decode_key(id).is_none() {
            return err(
                "invalid_id",
                format!("{field} contains a non-Ed25519 64-hex device key"),
            );
        }
        if let Some(previous) = previous {
            if previous >= id.as_str() {
                return err(
                    "unsorted_list",
                    format!("{field} must be sorted and unique"),
                );
            }
        }
        previous = Some(id.as_str());
    }
    Ok(())
}

pub(crate) fn validate_sorted_id_list(field: &str, ids: &[String]) -> Result<()> {
    let mut previous: Option<&str> = None;
    for id in ids {
        if !is_id(id) {
            return err("invalid_id", format!("{field} contains a non-64-hex id"));
        }
        if let Some(previous) = previous {
            if previous >= id.as_str() {
                return err(
                    "unsorted_list",
                    format!("{field} must be sorted and unique"),
                );
            }
        }
        previous = Some(id.as_str());
    }
    Ok(())
}

fn validate_sorted_token_ids(tokens: &[TokenRecord]) -> Result<()> {
    let mut previous: Option<&str> = None;
    for token in tokens {
        if let Some(previous) = previous {
            if previous >= token.id.as_str() {
                return err("unsorted_list", "tokens must be sorted by id and unique");
            }
        }
        previous = Some(token.id.as_str());
    }
    Ok(())
}

fn validate_sorted_revocations(revocations: &[TokenRevocation]) -> Result<()> {
    let mut previous: Option<&str> = None;
    for revocation in revocations {
        if let Some(previous) = previous {
            if previous >= revocation.token_id.as_str() {
                return err(
                    "unsorted_list",
                    "revocations must be sorted by token id and unique",
                );
            }
        }
        previous = Some(revocation.token_id.as_str());
    }
    Ok(())
}

pub(crate) fn validate_token_record(token: &TokenRecord, epoch: u64) -> Result<()> {
    if token.epoch != epoch {
        return err("token_epoch", "token epoch must equal the snapshot epoch");
    }
    if !is_id(&token.id)
        || !is_id(&token.token_hash)
        || !is_id(&token.issuer)
        || decode_key(&token.issuer).is_none()
    {
        return err(
            "invalid_token",
            "token id/hash must be 64-hex and issuer a device key",
        );
    }
    if normalize_token_name(&token.name).as_deref() != Some(token.name.as_str()) {
        return err("invalid_token_name", "token name must be normalized");
    }
    validate_id_list("token device_ids", &token.device_ids, false, MAX_MEMBERS)?;
    if token.tools.is_empty() || token.tools.len() > MAX_TOOLS {
        return err("invalid_token_tools", "token tools must be 1..=128 entries");
    }
    let mut previous: Option<&str> = None;
    for tool in &token.tools {
        if !valid_tool_name(tool) {
            return err("invalid_token_tools", "invalid tool name");
        }
        if let Some(previous) = previous {
            if previous >= tool.as_str() {
                return err("unsorted_list", "token tools must be sorted and unique");
            }
        }
        previous = Some(tool.as_str());
    }
    if let Some(expiry) = token.expires_at_ms {
        if expiry == 0 {
            return err("invalid_token_expiry", "token expiry must be positive");
        }
    }
    Ok(())
}

fn validate_signature_list(field: &str, entries: &[SignatureEntry], max: usize) -> Result<()> {
    if entries.len() > max {
        return err("cap_exceeded", format!("{field} exceeds {max} entries"));
    }
    let mut previous: Option<&str> = None;
    for entry in entries {
        if !is_id(&entry.signer) || !is_signature(&entry.sig) {
            return err(
                "invalid_signature_list",
                format!("{field} needs 64-hex signers and 128-hex signatures"),
            );
        }
        if let Some(previous) = previous {
            if previous >= entry.signer.as_str() {
                return err(
                    "unsorted_list",
                    format!("{field} must be sorted by signer and unique"),
                );
            }
        }
        previous = Some(entry.signer.as_str());
    }
    Ok(())
}

/// Validate a token mint body's semantic shape independent of current state.
pub(crate) fn validate_token_mint_body(body: &TokenMintBody) -> Result<()> {
    if !is_id(&body.token_id) || !is_id(&body.token_hash) {
        return err("invalid_token", "token id/hash must be 64-hex");
    }
    if normalize_token_name(&body.name).as_deref() != Some(body.name.as_str()) {
        return err("invalid_token_name", "token name must be normalized");
    }
    validate_id_list("token device_ids", &body.device_ids, false, MAX_MEMBERS)?;
    if body.tools.is_empty() || body.tools.len() > MAX_TOOLS {
        return err("invalid_token_tools", "token tools must be 1..=128 entries");
    }
    let mut previous: Option<&str> = None;
    for tool in &body.tools {
        if !valid_tool_name(tool) {
            return err("invalid_token_tools", "invalid tool name");
        }
        if let Some(previous) = previous {
            if previous >= tool.as_str() {
                return err("unsorted_list", "token tools must be sorted and unique");
            }
        }
        previous = Some(tool.as_str());
    }
    if let Some(expiry) = body.expires_at_ms {
        if expiry == 0 {
            return err("invalid_token_expiry", "token expiry must be positive");
        }
    }
    Ok(())
}

/// Sign an anchor recovery fence body with the offline anchor key.
pub fn sign_recovery_anchor(anchor_key: &SigningKey, fence: &FenceRecord) -> Result<String> {
    Ok(sign_domain(
        anchor_key,
        DOMAIN_RECOVERY,
        &fence.signing_payload()?,
    ))
}

/// Verify one acceptance entry against the unsigned fence payload.
pub fn verify_acceptance(entry: &SignatureEntry, domain: &str, fence: &FenceRecord) -> bool {
    let Ok(payload) = fence.signing_payload() else {
        return false;
    };
    verify_domain(&entry.signer, &entry.sig, domain, &payload)
}

/// Verify one admin-quorum fence signature.
pub fn verify_fence_signature(entry: &SignatureEntry, fence: &FenceRecord) -> bool {
    let Ok(payload) = fence.signing_payload() else {
        return false;
    };
    verify_domain(&entry.signer, &entry.sig, DOMAIN_FENCE, &payload)
}

/// Verify an anchor signature with a 64-hex anchor public key.
pub fn verify_recovery_anchor(anchor_pubkey: &str, fence: &FenceRecord) -> bool {
    let Some(signature) = fence.anchor_sig.as_deref() else {
        return false;
    };
    let Ok(payload) = fence.signing_payload() else {
        return false;
    };
    verify_domain(anchor_pubkey, signature, DOMAIN_RECOVERY, &payload)
}

/// Derive the group id of a genesis record (see [`FenceRecord::derive_group_id`]).
pub fn derive_group_id(genesis: &FenceRecord) -> Result<String> {
    genesis.derive_group_id()
}

/// Build, derive and sign a genesis fence from a caller-supplied 64-hex random nonce.
///
/// The genesis admins are the ids of `admin_keys` (every genesis admin signs and no one
/// else). `members` is sorted/deduplicated; it must contain every admin and not the anchor
/// key. `tokens` are sorted by id and their device/tool lists normalized, and must already
/// carry `epoch` equal to the genesis `epoch` (migration genesis at `epoch = E`). `name`
/// must already be normalized by [`normalize_group_name`]. `nonce_hex` must be 32 random
/// bytes as 64 lowercase hex characters (`[`GENESIS_NONCE_HEX_LEN`]`); the group id is
/// derived from the canonical unsigned genesis body and nonce, and the record id covers
/// the derived group id and nonce.
#[allow(clippy::too_many_arguments)]
pub fn build_genesis(
    admin_keys: &[&SigningKey],
    name: &str,
    members: &[String],
    epoch: u64,
    as_of_ms: u64,
    anchor_pubkey: &str,
    policy: GroupPolicy,
    mut tokens: Vec<TokenRecord>,
    nonce_hex: &str,
) -> Result<FenceRecord> {
    if admin_keys.is_empty() {
        return err("invalid_genesis", "genesis needs at least one admin key");
    }
    if !is_id(nonce_hex) {
        return err(
            "invalid_genesis_nonce",
            "genesis nonce must be 64 lowercase hex characters",
        );
    }
    let mut admin_ids: Vec<String> = admin_keys
        .iter()
        .map(|key| encode_hex(&key.verifying_key().to_bytes()))
        .collect();
    admin_ids.sort();
    let admin_count = admin_ids.len();
    admin_ids.dedup();
    if admin_ids.len() != admin_count {
        return err("invalid_genesis", "duplicate genesis admin key");
    }
    let mut member_ids = members.to_vec();
    member_ids.sort();
    member_ids.dedup();
    for token in &mut tokens {
        token.device_ids.sort();
        token.device_ids.dedup();
        token.tools.sort();
        token.tools.dedup();
    }
    tokens.sort_by(|left, right| left.id.cmp(&right.id));
    let snapshot = Snapshot {
        name: name.to_owned(),
        members: member_ids,
        admins: admin_ids,
        epoch,
        anchor_pubkey: anchor_pubkey.to_owned(),
        policy,
        tokens,
        revocations: Vec::new(),
    };
    snapshot.validate_shape()?;
    let mut fence = FenceRecord {
        v: RECORD_VERSION,
        kind: FenceKind::Genesis,
        group_id: String::new(),
        generation: 0,
        prev_fence: None,
        reason: FenceReason::Genesis,
        as_of_ms,
        genesis_nonce: Some(nonce_hex.to_owned()),
        snapshot,
        ops: Vec::new(),
        signatures: Vec::new(),
        admin_acceptances: Vec::new(),
        member_acceptances: Vec::new(),
        anchor_sig: None,
        id: String::new(),
    };
    fence.group_id = fence.derive_group_id()?;
    fence.id = fence.compute_id()?;
    let payload = fence.signing_payload()?;
    let mut signatures: Vec<SignatureEntry> = admin_keys
        .iter()
        .map(|key| SignatureEntry::sign(key, DOMAIN_FENCE, &payload))
        .collect();
    signatures.sort_by(|left, right| left.signer.cmp(&right.signer));
    fence.signatures = signatures;
    fence.verify_envelope()?;
    Ok(fence)
}

pub(crate) const ADMIN_ACCEPT_DOMAIN: &str = DOMAIN_ADMIN_ACCEPT;
pub(crate) const MEMBER_ACCEPT_DOMAIN: &str = DOMAIN_MEMBER_ACCEPT;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_and_token_names_are_normalized() {
        assert_eq!(normalize_group_name("  Local  "), Some("Local".to_owned()));
        assert_eq!(normalize_group_name(""), None);
        assert_eq!(normalize_group_name("a\nb"), None);
        assert_eq!(normalize_group_name(&"x".repeat(65)), None);
        assert_eq!(normalize_token_name(" work "), Some("work".to_owned()));
        assert!(!valid_tool_name("*"));
        assert!(!valid_tool_name("files.*"));
        assert!(valid_tool_name("runs.exec"));
    }

    #[test]
    fn invite_codes_are_128_bit_lowercase_hex() {
        let code = "0123456789abcdef0123456789abcdef";
        assert!(is_invite_code(code));
        assert!(!is_invite_code(&code.to_uppercase()));
        assert_eq!(invite_code_hash(code).len(), 64);
    }

    #[test]
    fn default_policy_is_valid() {
        let policy = GroupPolicy::default();
        policy.validate().expect("default policy");
        // A page holder's remote destructive call is opt-in per group, never the default.
        assert!(!policy.allow_member_destructive);
        assert!(GroupPolicy {
            allow_member_destructive: true,
            invite_ttl_ms: 1
        }
        .validate()
        .is_err());
    }
}
