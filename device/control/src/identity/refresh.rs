//! Refresh-credential custody for the hub control role (C5c-1).
//!
//! An entry credential is two things: a short-lived assertion (verified offline by the entry) and
//! a long-lived refresh credential (presented only to the control role). The entry keeps the hash
//! of the refresh credential in its own `entry-sessions.json` — the browser cookie record, at most
//! sixteen rows — and the control role is the **authority** for which refresh credentials are
//! live. This module is that authority: `<control>/refresh.json`, private (`0600` on Unix, where
//! a non-private file is refused on read rather than silently accepted), written atomically
//! without a backup copy, holding SHA-256 hashes only — a plaintext refresh credential never
//! touches the disk.
//!
//! Each row is `{refresh_hash, principal_id, workspace, role, expires_at_ms, created_at_ms}`:
//! - `refresh_hash` is `sha256_hex(64-lowercase-hex refresh credential)`;
//! - `expires_at_ms` is the sign-in instant plus thirty days, matching the entry's refresh
//!   cookie lifetime; rotation preserves the window, so a session cannot be extended forever by
//!   rotating it;
//! - expired rows are pruned and live rows are capped at [`MAX_REFRESH_ROWS`], evicting the oldest
//!   `created_at_ms` first.
//!
//! Rotation is one-time and has no grace copy in the control store: the old hash is replaced by
//! the new hash in the same atomic write. The entry's `entry-sessions.json` grace window and
//! rotation lock absorb concurrent browser requests so one browser rotation makes one upstream
//! refresh, not two.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::store::atomic;
use crate::workspace::Role;
use crate::{hash, hex};

/// The refresh store's file name under the control directory.
pub const REFRESH_FILE: &str = "refresh.json";

/// The refresh credential's lifetime: thirty days, matching the entry's refresh cookie.
pub const REFRESH_LIFETIME_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// How many live refresh rows the store keeps at most (expired rows are pruned first, then the
/// oldest by `created_at_ms`).
pub const MAX_REFRESH_ROWS: usize = 256;

/// The stored document's schema tag; another spelling is refused as an unreadable store.
pub const REFRESH_SCHEMA: &str = "control.refresh.v1";

/// One live refresh credential row: what the control role needs to re-mint an assertion and
/// nothing that would let a local reader replay the credential.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshRow {
    /// SHA-256 of the 64-hex refresh credential, never the credential itself.
    pub refresh_hash: String,
    /// The principal the refreshed assertion names, 32 lowercase hex (the owner is 32 zeros).
    pub principal_id: String,
    /// The workspace the credential belongs to, 32 lowercase hex.
    pub workspace: String,
    /// The role the refreshed assertion claims.
    pub role: Role,
    /// When the refresh credential stops working, Unix milliseconds.
    pub expires_at_ms: u64,
    /// When the session was first issued, Unix milliseconds.
    pub created_at_ms: u64,
}

/// The document written to `refresh.json`: one schema tag and the live rows.
#[derive(Serialize, Deserialize)]
struct RefreshFile {
    schema: String,
    rows: Vec<RefreshRow>,
}

/// Why a refresh-store operation refused. Closed: the wire answers are `bad_refresh` for a
/// missing credential and `control_identity_unavailable` for a store fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshError {
    /// No live row names the presented refresh credential (unknown, expired, rotated or revoked).
    Unknown,
    /// The store could not be read or written; nothing was rotated or revoked.
    Storage,
}

impl RefreshError {
    /// The closed refusal code for this store outcome.
    pub fn code(self) -> &'static str {
        match self {
            RefreshError::Unknown => "bad_refresh",
            RefreshError::Storage => "control_identity_unavailable",
        }
    }
}

/// The control-owned refresh credentials under `<control>/refresh.json`.
///
/// All mutations take the internal lock, read the file, change the rows and write the whole
/// document atomically (private, no `.bak`), so the file on disk is the one authority: a restart
/// (or a second `RefreshCustody::open` over the same control directory) sees exactly the rows the
/// last operation persisted.
pub struct RefreshCustody {
    path: PathBuf,
    /// Serialises read-modify-write transactions; the file stays the authority, not memory.
    lock: Mutex<()>,
}

impl RefreshCustody {
    /// Open the custody under `control_dir`, validating an existing store's shape. A missing file
    /// is an empty store; a corrupt file is refused (`Storage`) rather than silently reset.
    pub fn open(control_dir: impl AsRef<Path>) -> Result<Self, RefreshError> {
        let path = control_dir.as_ref().join(REFRESH_FILE);
        Self::load(&path)?;
        Ok(Self {
            path,
            lock: Mutex::new(()),
        })
    }

    /// The file this custody persists to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// One fresh 64-lowercase-hex refresh credential from the OS CSPRNG.
    pub fn new_refresh() -> String {
        hex::encode(&crate::auth::random_32())
    }

    /// The hash a row keeps for one refresh credential.
    pub fn hash_refresh(refresh: &str) -> String {
        hash::sha256_hex(refresh.as_bytes())
    }

    /// The live rows on disk, as a read-only view (tests and operator facts).
    pub fn rows(&self) -> Result<Vec<RefreshRow>, RefreshError> {
        let _guard = self.lock();
        Self::load(&self.path)
    }

    /// Issue one refresh credential for `principal_id`/`workspace`/`role` at `now_ms`: prune
    /// expired rows, evict the oldest past [`MAX_REFRESH_ROWS`], then persist atomically.
    pub fn issue(
        &self,
        refresh: &str,
        principal_id: &str,
        workspace: &str,
        role: Role,
        now_ms: u64,
    ) -> Result<RefreshRow, RefreshError> {
        let _guard = self.lock();
        let mut rows = Self::load(&self.path)?;
        Self::prune(&mut rows, now_ms);
        let row = RefreshRow {
            refresh_hash: Self::hash_refresh(refresh),
            principal_id: principal_id.to_owned(),
            workspace: workspace.to_owned(),
            role,
            expires_at_ms: now_ms.saturating_add(REFRESH_LIFETIME_MS),
            created_at_ms: now_ms,
        };
        rows.push(row.clone());
        Self::cap(&mut rows);
        self.save(&rows)?;
        Ok(row)
    }

    /// The live row a presented refresh credential names. An expired row is removed (persisted
    /// best-effort) and refused as [`RefreshError::Unknown`].
    pub fn lookup(&self, presented: &str, now_ms: u64) -> Result<RefreshRow, RefreshError> {
        let _guard = self.lock();
        let mut rows = Self::load(&self.path)?;
        let before = rows.len();
        let wanted = Self::hash_refresh(presented);
        let found = rows.iter().find(|row| row.refresh_hash == wanted).cloned();
        Self::prune(&mut rows, now_ms);
        if rows.len() != before {
            let _ = self.save(&rows);
        }
        match found {
            Some(row) if row.expires_at_ms > now_ms => Ok(row),
            _ => Err(RefreshError::Unknown),
        }
    }

    /// Rotate the live row a presented refresh credential names: replace its hash with the hash
    /// of `next_refresh`, preserving the principal, workspace, role and expiry window, in one
    /// atomic write. Returns the old row (the facts the replacement is minted from). An unknown,
    /// expired or already-rotated credential is [`RefreshError::Unknown`] and changes nothing.
    pub fn rotate(
        &self,
        presented: &str,
        next_refresh: &str,
        now_ms: u64,
    ) -> Result<RefreshRow, RefreshError> {
        let _guard = self.lock();
        let mut rows = Self::load(&self.path)?;
        let before = rows.len();
        let wanted = Self::hash_refresh(presented);
        Self::prune(&mut rows, now_ms);
        let Some(index) = rows.iter().position(|row| row.refresh_hash == wanted) else {
            if rows.len() != before {
                let _ = self.save(&rows);
            }
            return Err(RefreshError::Unknown);
        };
        let old = rows[index].clone();
        let mut next = old.clone();
        next.refresh_hash = Self::hash_refresh(next_refresh);
        rows[index] = next;
        self.save(&rows)?;
        Ok(old)
    }

    /// Revoke the live row a presented refresh credential names, persisting the removal before
    /// answering. Unknown, expired and already-rotated credentials are [`RefreshError::Unknown`].
    pub fn revoke(&self, presented: &str, now_ms: u64) -> Result<RefreshRow, RefreshError> {
        let _guard = self.lock();
        let mut rows = Self::load(&self.path)?;
        let before = rows.len();
        let wanted = Self::hash_refresh(presented);
        Self::prune(&mut rows, now_ms);
        let Some(index) = rows.iter().position(|row| row.refresh_hash == wanted) else {
            if rows.len() != before {
                let _ = self.save(&rows);
            }
            return Err(RefreshError::Unknown);
        };
        let removed = rows.remove(index);
        self.save(&rows)?;
        Ok(removed)
    }

    /// Load the store: a missing file is empty; any other read/parse/schema fault is `Storage`.
    fn load(path: &Path) -> Result<Vec<RefreshRow>, RefreshError> {
        match std::fs::read(path) {
            Ok(bytes) => {
                verify_private(path)?;
                let file: RefreshFile =
                    serde_json::from_slice(&bytes).map_err(|_| RefreshError::Storage)?;
                if file.schema != REFRESH_SCHEMA {
                    return Err(RefreshError::Storage);
                }
                Ok(file.rows)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(_) => Err(RefreshError::Storage),
        }
    }

    /// Persist the whole document atomically, private, without a `.bak` recovery copy.
    fn save(&self, rows: &[RefreshRow]) -> Result<(), RefreshError> {
        if let Some(parent) = self.path.parent() {
            atomic::create_data_dir(parent).map_err(|_| RefreshError::Storage)?;
        }
        let file = RefreshFile {
            schema: REFRESH_SCHEMA.to_owned(),
            rows: rows.to_vec(),
        };
        atomic::write_json_atomic_without_backup(&self.path, &file)
            .map_err(|_| RefreshError::Storage)
    }

    /// Drop expired rows (`expires_at_ms <= now_ms`).
    fn prune(rows: &mut Vec<RefreshRow>, now_ms: u64) {
        rows.retain(|row| row.expires_at_ms > now_ms);
    }

    /// Keep at most [`MAX_REFRESH_ROWS`] live rows, evicting the oldest `created_at_ms` first.
    fn cap(rows: &mut Vec<RefreshRow>) {
        if rows.len() > MAX_REFRESH_ROWS {
            rows.sort_by_key(|row| row.created_at_ms);
            rows.drain(..rows.len() - MAX_REFRESH_ROWS);
        }
    }
}

/// Refuse a refresh store another local account could read: it holds session refresh hashes.
fn verify_private(path: &Path) -> Result<(), RefreshError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let metadata = std::fs::metadata(path).map_err(|_| RefreshError::Storage)?;
        let mode = metadata.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(RefreshError::Storage);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}
