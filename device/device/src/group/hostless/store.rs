//! Node-local hostless persistence beside slice-1's ledger document.
//!
//! Under `<data>/group-hostless/v1/`:
//! - `ledger.json` — owned by slice-1 [`crate::group::fence::HostlessStore`] (the records; canonical
//!   state is always recomputed by [`crate::group::fence::Ledger`] on load);
//! - `node.json` — non-replicated local metadata: bootstrap hints, issuer-local invite codes,
//!   proposal notes/declines, deferred membership cleanup, invite-reissue marker, last recovery;
//! - `presence.json` — this machine's own peer observations only.
//!
//! Everything here is owner-only, written atomically (private random sibling + `sync_all` +
//! rename + directory fsync), size-bounded before decode, and fail-closed: a malformed, foreign,
//! oversized or looser-mode file is a closed error, never a silent reset of group state. None of
//! these files is authority: losing or corrupting `node.json`/`presence.json` never changes the
//! signed chain. The anchor private key and AI token plaintext are never written here.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::protocol::{InviteHints, PeerHint};
use crate::group::fence::{HOSTLESS_NAMESPACE, HOSTLESS_VERSION_DIR};

/// Format marker of `node.json`.
pub const NODE_FORMAT: &str = "summrise-hostless-node";
/// Format marker of `presence.json`.
pub const PRESENCE_FORMAT: &str = "summrise-hostless-presence";
/// Version of both local documents.
pub const LOCAL_DOC_VERSION: u32 = 1;
/// `node.json` file name.
pub const NODE_FILE: &str = "node.json";
/// `presence.json` file name.
pub const PRESENCE_FILE: &str = "presence.json";
/// Maximum bytes read for `node.json`.
pub const MAX_NODE_DOC_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum bytes read for `presence.json`.
pub const MAX_PRESENCE_DOC_BYTES: u64 = 512 * 1024;

/// Why a node-local document could not be used.
#[derive(Debug)]
pub enum LocalStoreError {
    Io(io::Error),
    /// The document is malformed, foreign, oversized or has an unsafe file mode. Closed error.
    Corrupt(String),
}

impl std::fmt::Display for LocalStoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "hostless local store I/O error: {error}"),
            Self::Corrupt(detail) => write!(formatter, "hostless local store is corrupt: {detail}"),
        }
    }
}

impl std::error::Error for LocalStoreError {}

impl From<io::Error> for LocalStoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// One issuer-local invite code (never replicated; the ledger holds only its hash). Kept only
/// while the invite is live so an admin can re-show a code they just minted; pruned whenever the
/// live view no longer contains the invite.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LocalInvite {
    pub code: String,
    pub created_ms: u64,
    pub expires_at_ms: u64,
    #[serde(default)]
    pub expected_device_id: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    /// Whether this device issued the invite (only the issuer holds the code).
    #[serde(default)]
    pub issued_here: bool,
}

/// Local notes for one fence proposal. The signed fence body lives in `ledger.json` (as a
/// non-canonical copy); this is only UX/tracking metadata.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProposalMeta {
    /// Device that first proposed the fence (may be any eligible admin).
    #[serde(default)]
    pub proposed_by: String,
    #[serde(default)]
    pub created_ms: u64,
    #[serde(default)]
    pub expires_at_ms: u64,
    /// Human kind (`admin_add`, `admin_remove`, `admin_leave`, `policy`, `epoch_bump`, `compact`).
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub target_device_id: Option<String>,
    /// One-time correlation code for `pair`/`pair/redeem` (never authority).
    #[serde(default)]
    pub pairing_code: Option<String>,
    /// This device declined the proposal as target.
    #[serde(default)]
    pub declined: bool,
    /// A peer withdrew it (best-effort local mark).
    #[serde(default)]
    pub withdrawn: bool,
}

/// Recovery bookkeeping: the last recovery fence this node applied.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecoveryRecord {
    pub fence_id: String,
    pub epoch: u64,
    pub applied_ms: u64,
}

/// Extra recovery-chain proof carried with an offline recovery blob so a removed/stale device can
/// verify `prev_fence` against the canonical chain it missed. Records are ordinary signed fences.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PendingRecovery {
    /// The recovery fence body (possibly missing anchor signature / acceptances while the
    /// operator collects them offline).
    pub fence: Value,
    /// Additional signed fences proving the chain up to `prev_fence` (for a stale device).
    #[serde(default)]
    pub proof: Vec<Value>,
    /// Operations referenced by the chain proof's fences (for example a committed token
    /// revocation); kept so a fresh device can rebuild an ops-bearing base chain when it later
    /// accepts the pending recovery. Older pending records omit this field (empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<Value>,
    pub imported_ms: u64,
}

/// The non-replicated local document `node.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeDocument {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub hints: Vec<PeerHint>,
    #[serde(default)]
    pub invite_hints: InviteHints,
    #[serde(default)]
    pub invite_codes: BTreeMap<String, LocalInvite>,
    #[serde(default)]
    pub proposals: BTreeMap<String, ProposalMeta>,
    /// Fence ids this node withdrew or saw withdrawn: never sign/apply them again locally.
    #[serde(default)]
    pub withdrawn: BTreeMap<String, u64>,
    /// Locally known member display names (learned from hints/ping; display only, not authority).
    #[serde(default)]
    pub names: BTreeMap<String, String>,
    /// This machine's own display name (from hints or the host environment; display only).
    #[serde(default)]
    pub self_name: Option<String>,
    /// The random 32-byte nonce this machine used when it created the group (hex), kept so a
    /// creator can re-derive the group id it wrote. Not authority and never replicated.
    #[serde(default)]
    pub genesis_nonce: Option<String>,
    /// Local clock when this machine left (for `left`; display only).
    #[serde(default)]
    pub left_ms: Option<u64>,
    /// Local clock when this machine observed itself removed from the member set.
    #[serde(default)]
    pub removed_ms: Option<u64>,
    /// Local `fence_id → proposal_id` correlation (proposal id is the fence id).
    #[serde(default)]
    pub last_sync_ms: u64,
    /// Time of the most recent invite issue; used for `invite_reissue_required`.
    #[serde(default)]
    pub last_invite_created_ms: u64,
    /// A fence cleared live invites at `at_ms`; true until a fresh invite is issued.
    #[serde(default)]
    pub invite_reissue_required: bool,
    #[serde(default)]
    pub cleared_at_ms: Option<u64>,
    #[serde(default)]
    pub cleared_by_fence_id: Option<String>,
    #[serde(default)]
    pub cleared_reason: Option<String>,
    #[serde(default)]
    pub last_recovery: Option<RecoveryRecord>,
    #[serde(default)]
    pub pending_recovery: Option<PendingRecovery>,
    /// Local bounded buffer of operations whose parents have not arrived yet (never authority;
    /// never persisted in ledger.json or counted against the stored-op cap). Re-evaluated on every
    /// merge; stale-context entries are dropped when the canonical fence changes.
    #[serde(default)]
    pub pending_ops: Vec<Value>,
    /// Slice-5 migration marker (`{migrated, from, epoch, bundle_hash, migrated_ms, pilot}`).
    #[serde(default)]
    pub migration: Option<Value>,
}

impl Default for NodeDocument {
    fn default() -> Self {
        Self {
            format: NODE_FORMAT.to_owned(),
            version: LOCAL_DOC_VERSION,
            hints: Vec::new(),
            invite_hints: InviteHints::default(),
            invite_codes: BTreeMap::new(),
            proposals: BTreeMap::new(),
            withdrawn: BTreeMap::new(),
            names: BTreeMap::new(),
            self_name: None,
            genesis_nonce: None,
            left_ms: None,
            removed_ms: None,
            last_sync_ms: 0,
            last_invite_created_ms: 0,
            invite_reissue_required: false,
            cleared_at_ms: None,
            cleared_by_fence_id: None,
            cleared_reason: None,
            last_recovery: None,
            pending_recovery: None,
            pending_ops: Vec::new(),
            migration: None,
        }
    }
}

/// One local presence observation: when this machine last observed the peer, and how.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PeerObservation {
    /// Last time an authenticated peer exchange succeeded (local clock).
    #[serde(default)]
    pub last_seen_ms: u64,
    /// Last time this machine attempted to observe the peer (success or failure).
    #[serde(default)]
    pub last_attempt_ms: u64,
    /// Whether the last attempt succeeded.
    #[serde(default)]
    pub last_ok: bool,
    /// Short, non-secret error label of the last failed attempt (`unreachable`, `timeout`, ...).
    #[serde(default)]
    pub last_error: Option<String>,
}

/// The local presence document `presence.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresenceDocument {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub peers: BTreeMap<String, PeerObservation>,
    #[serde(default)]
    pub observed_ms: u64,
}

impl Default for PresenceDocument {
    fn default() -> Self {
        Self {
            format: PRESENCE_FORMAT.to_owned(),
            version: LOCAL_DOC_VERSION,
            peers: BTreeMap::new(),
            observed_ms: 0,
        }
    }
}

/// Where the node-local documents live (`<data>/group-hostless/v1/`).
#[derive(Clone, Debug)]
pub struct NodeStore {
    namespace: PathBuf,
}

impl NodeStore {
    /// Build the handle rooted at the device's data directory.
    pub fn new(data: &Path) -> Self {
        Self {
            namespace: data.join(HOSTLESS_NAMESPACE).join(HOSTLESS_VERSION_DIR),
        }
    }

    /// `node.json` path.
    pub fn node_path(&self) -> PathBuf {
        self.namespace.join(NODE_FILE)
    }

    /// `presence.json` path.
    pub fn presence_path(&self) -> PathBuf {
        self.namespace.join(PRESENCE_FILE)
    }

    /// Load `node.json`, or the default document when this data directory has never written one.
    /// A `ledger.json` from slice-5 migration with no `node.json` is a valid fresh local document.
    pub fn load_node(&self) -> Result<NodeDocument, LocalStoreError> {
        let path = self.node_path();
        let Some(bytes) = read_private_bounded(&path, MAX_NODE_DOC_BYTES)? else {
            return Ok(NodeDocument::default());
        };
        let document: NodeDocument = serde_json::from_slice(&bytes).map_err(|error| {
            LocalStoreError::Corrupt(format!("node.json is not a node document: {error}"))
        })?;
        if document.format != NODE_FORMAT {
            return Err(LocalStoreError::Corrupt(format!(
                "unknown hostless node format {:?}",
                document.format
            )));
        }
        if document.version != LOCAL_DOC_VERSION {
            return Err(LocalStoreError::Corrupt(format!(
                "unsupported hostless node document version {}",
                document.version
            )));
        }
        Ok(document)
    }

    /// Atomically replace `node.json`.
    pub fn save_node(&self, document: &NodeDocument) -> Result<(), LocalStoreError> {
        if document.format != NODE_FORMAT || document.version != LOCAL_DOC_VERSION {
            return Err(LocalStoreError::Corrupt(
                "refusing to write a node document with a foreign format/version".to_owned(),
            ));
        }
        let bytes = serde_json::to_vec(document).map_err(|error| {
            LocalStoreError::Corrupt(format!("cannot encode node.json: {error}"))
        })?;
        if bytes.len() as u64 > MAX_NODE_DOC_BYTES {
            return Err(LocalStoreError::Corrupt(
                "node.json would exceed its size bound".to_owned(),
            ));
        }
        atomic_write_private(&self.node_path(), &bytes)
    }

    /// Load `presence.json`, or the default document when absent.
    pub fn load_presence(&self) -> Result<PresenceDocument, LocalStoreError> {
        let path = self.presence_path();
        let Some(bytes) = read_private_bounded(&path, MAX_PRESENCE_DOC_BYTES)? else {
            return Ok(PresenceDocument::default());
        };
        let document: PresenceDocument = serde_json::from_slice(&bytes).map_err(|error| {
            LocalStoreError::Corrupt(format!("presence.json is malformed: {error}"))
        })?;
        if document.format != PRESENCE_FORMAT {
            return Err(LocalStoreError::Corrupt(format!(
                "unknown hostless presence format {:?}",
                document.format
            )));
        }
        if document.version != LOCAL_DOC_VERSION {
            return Err(LocalStoreError::Corrupt(format!(
                "unsupported presence document version {}",
                document.version
            )));
        }
        Ok(document)
    }

    /// Atomically replace `presence.json`.
    pub fn save_presence(&self, document: &PresenceDocument) -> Result<(), LocalStoreError> {
        let bytes = serde_json::to_vec(document).map_err(|error| {
            LocalStoreError::Corrupt(format!("cannot encode presence.json: {error}"))
        })?;
        if bytes.len() as u64 > MAX_PRESENCE_DOC_BYTES {
            return Err(LocalStoreError::Corrupt(
                "presence.json would exceed its size bound".to_owned(),
            ));
        }
        atomic_write_private(&self.presence_path(), &bytes)
    }
}

/// Read one owner-only file with a hard size bound; `None` when it does not exist.
fn read_private_bounded(path: &Path, max_bytes: u64) -> Result<Option<Vec<u8>>, LocalStoreError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(LocalStoreError::Io(error)),
    };
    if !metadata.is_file() {
        return Err(LocalStoreError::Corrupt(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    if metadata.len() > max_bytes {
        return Err(LocalStoreError::Corrupt(format!(
            "{} is {} bytes, above the {max_bytes}-byte bound",
            path.display(),
            metadata.len()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(LocalStoreError::Corrupt(format!(
                "{} is not owner-only (mode {mode:o})",
                path.display()
            )));
        }
    }
    #[cfg(not(unix))]
    let _ = &metadata;
    let bytes = fs::read(path)?;
    if bytes.len() as u64 > max_bytes {
        return Err(LocalStoreError::Corrupt(format!(
            "{} grew past the {max_bytes}-byte bound while reading",
            path.display()
        )));
    }
    Ok(Some(bytes))
}

/// Atomically replace `path`: bytes land in a fresh private random sibling, are flushed, and the
/// sibling is renamed over the destination; the parent directory is fsynced (Unix) so a power loss
/// after `Ok(())` cannot lose the directory entry.
pub(crate) fn atomic_write_private(path: &Path, bytes: &[u8]) -> Result<(), LocalStoreError> {
    let Some(parent) = path.parent() else {
        return Err(LocalStoreError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path has no parent directory",
        )));
    };
    crate::fsutil::create_private_dir(parent)?;
    let (temporary, mut file) = crate::fsutil::create_new_sibling_private(path)?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(LocalStoreError::Io(error));
    }
    drop(file);
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(LocalStoreError::Io(error));
    }
    fsync_dir(parent)?;
    Ok(())
}

/// Flush a directory entry to stable storage where the platform supports it.
pub(crate) fn fsync_dir(directory: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let handle = fs::File::open(directory)?;
        handle.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = directory;
        Ok(())
    }
}
