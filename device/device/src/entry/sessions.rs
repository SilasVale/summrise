//! The entry's own browser sessions: the rows a refresh cookie is checked against.
//!
//! The entry is the only place that sees a browser's cookies, so it keeps the one small store
//! that makes them revocable: a row per signed-in browser, keyed by the SHA-256 of its refresh
//! token (the token itself is never stored), carrying the CSRF value and the principal facts the
//! signed assertion already proved.
//!
//! **A REFRESH IS ONE-TIME AND SHARED.** The token rotates on every use, and the old hash stays
//! usable for [`REFRESH_GRACE_MS`] so a response lost in flight does not sign the browser out.
//! Concurrent requests for one row take the row's lock ([`EntrySessions::rotation_lock`]) and only
//! the first one rotates: the others find the old hash in the grace window and reuse the row, so
//! one browser refresh is one upstream call, never a thundering herd.
//!
//! The file is credential-grade (a refresh hash is enough to present the cookie), so it is written
//! atomically through the private-file discipline: `0600` on Unix, a protected DACL on Windows,
//! and no recovery copy - a `.bak` would keep a signed-out session alive.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use summrise_protocol::principal::Role;

/// The file under the device data directory.
pub(crate) const SESSIONS_FILE: &str = "entry-sessions.json";

/// The schema this build writes and reads; an unknown one is refused whole.
pub(crate) const SESSIONS_SCHEMA: &str = "entry.sessions.v1";

/// The most rows kept: the brief's cap, so the store cannot grow with browsers.
pub(crate) const MAX_ROWS: usize = 16;

/// How long a rotated-away refresh hash stays valid: one response's round trip.
pub(crate) const REFRESH_GRACE_MS: u64 = 60_000;

/// The most per-row locks remembered at once. A lock nobody holds or waits for is evicted first.
pub(crate) const MAX_ROTATION_LOCKS: usize = 64;

/// The refresh cookie's life: thirty days, the same scale the console session uses.
pub(crate) const REFRESH_LIFETIME_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// One signed-in browser.
///
/// The assertion travels in its own cookie; this row is what makes it revocable and what a
/// refresh rotates. No field here is ever answered to the browser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct EntrySession {
    /// 16 hex, this row's stable id.
    pub(crate) id: String,
    /// SHA-256 of the refresh token, 64 hex. The token itself is never stored.
    pub(crate) refresh_hash: String,
    /// The CSRF value a form must echo, 64 hex.
    pub(crate) csrf: String,
    /// The principal the assertion named.
    pub(crate) principal_id: String,
    /// The workspace the assertion named, hex.
    pub(crate) workspace: String,
    /// The role the assertion claimed.
    pub(crate) role: Role,
    /// The workspace epoch the assertion claimed.
    pub(crate) epoch: u64,
    /// When the refresh token stops being usable.
    pub(crate) expires_at_ms: u64,
    /// When this row was created.
    pub(crate) created_at_ms: u64,
}

/// What the on-disk document is.
#[derive(Serialize, Deserialize)]
struct SessionFile {
    schema: String,
    rows: Vec<EntrySession>,
}

/// Why the store could not be read or written.
#[derive(Debug)]
pub(crate) enum SessionStoreError {
    /// The file exists but cannot be used (unreadable, wrong schema, not private).
    Unusable(String),
    /// The write failed.
    Io(std::io::Error),
}

impl std::fmt::Display for SessionStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionStoreError::Unusable(detail) => {
                write!(f, "the entry session store is unusable: {detail}")
            }
            SessionStoreError::Io(error) => write!(f, "the entry session store: {error}"),
        }
    }
}

impl From<std::io::Error> for SessionStoreError {
    fn from(error: std::io::Error) -> Self {
        SessionStoreError::Io(error)
    }
}

/// Why a refresh did not resolve to a row.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RefreshRefusal {
    /// No row holds this hash and no grace entry does.
    Unknown,
    /// The row (and its grace entry) have expired.
    Expired,
    /// The rotation could not be persisted.
    Store,
}

/// The outcome of one refresh: the row, and the new refresh token when this call rotated it.
///
/// `refresh` is `None` for a concurrent request that shared another's rotation: its browser keeps
/// the cookie it already has, which the grace window keeps valid.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Rotated {
    pub(crate) session: EntrySession,
    pub(crate) refresh: Option<String>,
}

struct State {
    rows: Vec<EntrySession>,
    /// Rotated-away hashes that stay valid for a while: old hash -> (row id, valid until).
    grace: HashMap<String, (String, u64)>,
    /// One lock per row id, taken across an upstream call so a row refreshes once.
    locks: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
}

/// The bounded, persisted session rows.
pub(crate) struct EntrySessions {
    path: PathBuf,
    state: Mutex<State>,
}

impl EntrySessions {
    /// Open the store under `data`, reading whatever a previous run left.
    ///
    /// A missing file is an empty store. An unreadable or non-private one is a refusal, never a
    /// silent reset: a store that lost its rows would sign every browser out without a word.
    pub(crate) fn open(data: impl AsRef<Path>) -> Result<Self, SessionStoreError> {
        let path = data.as_ref().join(SESSIONS_FILE);
        let mut rows = match std::fs::read(&path) {
            Ok(bytes) => {
                verify_private(&path)?;
                let file: SessionFile = serde_json::from_slice(&bytes)
                    .map_err(|error| SessionStoreError::Unusable(error.to_string()))?;
                if file.schema != SESSIONS_SCHEMA {
                    return Err(SessionStoreError::Unusable(format!(
                        "schema '{}' is not {SESSIONS_SCHEMA}",
                        file.schema
                    )));
                }
                file.rows
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(SessionStoreError::Unusable(error.to_string())),
        };
        rows.truncate(MAX_ROWS);
        Ok(Self {
            path,
            state: Mutex::new(State {
                rows,
                grace: HashMap::new(),
                locks: HashMap::new(),
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The rows, for a test or a store-wide sweep.
    #[cfg(test)]
    pub(crate) fn rows(&self) -> Vec<EntrySession> {
        self.lock().rows.clone()
    }

    /// The per-row single-flight lock: held across the upstream refresh so one row refreshes once.
    ///
    /// The lock is keyed by the presented token's row (or by the token itself when no row matches),
    /// so two requests carrying the same refresh token wait for each other.
    pub(crate) fn rotation_lock(&self, presented_hash: &str) -> Arc<tokio::sync::Mutex<()>> {
        let key = {
            let state = self.lock();
            state
                .rows
                .iter()
                .find(|row| row.refresh_hash == presented_hash)
                .map(|row| row.id.clone())
                .or_else(|| state.grace.get(presented_hash).map(|(id, _)| id.clone()))
                .unwrap_or_else(|| presented_hash.to_owned())
        };
        let mut state = self.lock();
        // Bounded: a lock is only useful while somebody holds or waits for it, so an entry with
        // no other reference can be forgotten. Without this every distinct token ever presented
        // would leave a row here for the process's life.
        if state.locks.len() >= MAX_ROTATION_LOCKS {
            state.locks.retain(|_, lock| Arc::strong_count(lock) > 1);
        }
        Arc::clone(state.locks.entry(key).or_default())
    }

    /// Insert one row, evicting expired rows first and then the oldest, and persist.
    pub(crate) fn insert(&self, row: EntrySession, now_ms: u64) -> Result<(), SessionStoreError> {
        let mut state = self.lock();
        Self::evict(&mut state, now_ms);
        state.rows.push(row);
        if state.rows.len() > MAX_ROWS {
            let excess = state.rows.len() - MAX_ROWS;
            state.rows.sort_by_key(|row| row.created_at_ms);
            state.rows.drain(..excess);
        }
        self.save(&state)
    }

    /// The row a refresh token names, or why it names none.
    pub(crate) fn resolve(
        &self,
        presented_hash: &str,
        now_ms: u64,
    ) -> Result<EntrySession, RefreshRefusal> {
        let mut state = self.lock();
        state.grace.retain(|_, (_, until)| *until > now_ms);
        if let Some(row) = state
            .rows
            .iter()
            .find(|row| row.refresh_hash == presented_hash)
            .cloned()
        {
            return if row.expires_at_ms > now_ms {
                Ok(row)
            } else {
                Err(RefreshRefusal::Expired)
            };
        }
        match state.grace.get(presented_hash) {
            Some((id, until)) if *until > now_ms => state
                .rows
                .iter()
                .find(|row| &row.id == id)
                .cloned()
                .ok_or(RefreshRefusal::Unknown),
            Some(_) => Err(RefreshRefusal::Expired),
            None => Err(RefreshRefusal::Unknown),
        }
    }

    /// Whether `presented_hash` is still the row's current token (rather than a grace entry).
    ///
    /// Only a current token may start a rotation; a grace entry is answered with the row and no
    /// new token, which is what makes concurrent refreshes share one rotation.
    pub(crate) fn is_current(&self, presented_hash: &str) -> bool {
        self.lock()
            .rows
            .iter()
            .any(|row| row.refresh_hash == presented_hash)
    }

    /// Rotate `presented_hash` to a fresh token, returning the row and the new token.
    ///
    /// Must be called while holding [`Self::rotation_lock`] for this token. A hash that is only in
    /// the grace window is not rotated again: its row is returned with no new token.
    pub(crate) fn rotate(
        &self,
        presented_hash: &str,
        next_refresh: &str,
        now_ms: u64,
    ) -> Result<Rotated, RefreshRefusal> {
        let mut state = self.lock();
        state.grace.retain(|_, (_, until)| *until > now_ms);
        if let Some(row) = state
            .rows
            .iter_mut()
            .find(|row| row.refresh_hash == presented_hash)
        {
            if row.expires_at_ms <= now_ms {
                return Err(RefreshRefusal::Expired);
            }
            let refresh = next_refresh.to_owned();
            let next_hash = crate::entry::auth::sha256_hex(refresh.as_bytes());
            let old_hash = std::mem::replace(&mut row.refresh_hash, next_hash);
            let id = row.id.clone();
            let session = row.clone();
            state
                .grace
                .insert(old_hash, (id, now_ms.saturating_add(REFRESH_GRACE_MS)));
            self.save(&state).map_err(|error| {
                eprintln!("summrise-device: the entry session could not be persisted: {error}");
                RefreshRefusal::Store
            })?;
            return Ok(Rotated {
                session,
                refresh: Some(refresh),
            });
        }
        if let Some((id, _)) = state.grace.get(presented_hash) {
            if let Some(row) = state.rows.iter().find(|row| &row.id == id) {
                return Ok(Rotated {
                    session: row.clone(),
                    refresh: None,
                });
            }
        }
        Err(RefreshRefusal::Unknown)
    }

    /// Remove one row by id (sign-out), persisting the removal before adopting it.
    pub(crate) fn remove(&self, id: &str) -> Result<bool, SessionStoreError> {
        let mut state = self.lock();
        let before = state.rows.len();
        state.rows.retain(|row| row.id != id);
        state.grace.retain(|_, (row, _)| row != id);
        let removed = state.rows.len() != before;
        if removed {
            self.save(&state)?;
        }
        Ok(removed)
    }

    /// Drop expired rows, then oldest-first to the cap.
    fn evict(state: &mut State, now_ms: u64) {
        state.rows.retain(|row| row.expires_at_ms > now_ms);
        if state.rows.len() > MAX_ROWS {
            let excess = state.rows.len() - MAX_ROWS;
            state.rows.sort_by_key(|row| row.created_at_ms);
            state.rows.drain(..excess);
        }
    }

    /// Write the document atomically through the private-file discipline.
    fn save(&self, state: &State) -> Result<(), SessionStoreError> {
        let file = SessionFile {
            schema: SESSIONS_SCHEMA.to_owned(),
            rows: state.rows.clone(),
        };
        let text = serde_json::to_vec_pretty(&file).map_err(|error| {
            SessionStoreError::Unusable(format!("the rows do not serialize: {error}"))
        })?;
        let (temporary, mut handle) = crate::fsutil::create_new_sibling_private(&self.path)?;
        handle.write_all(&text)?;
        handle.sync_all()?;
        drop(handle);
        #[cfg(windows)]
        if let Err(detail) = summrise_winsec::protect_file(&temporary) {
            let _ = std::fs::remove_file(&temporary);
            return Err(SessionStoreError::Unusable(detail));
        }
        std::fs::rename(&temporary, &self.path).inspect_err(|_| {
            let _ = std::fs::remove_file(&temporary);
        })?;
        Ok(())
    }
}

/// Refuse a session file another user could read: the refresh hash is a credential.
fn verify_private(path: &Path) -> Result<(), SessionStoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .map_err(|error| SessionStoreError::Unusable(error.to_string()))?
            .permissions()
            .mode()
            & 0o777;
        if mode & 0o077 != 0 {
            return Err(SessionStoreError::Unusable(format!(
                "mode {mode:04o}; it holds refresh hashes and must be 0600"
            )));
        }
    }
    #[cfg(windows)]
    {
        summrise_winsec::verify(path).map_err(SessionStoreError::Unusable)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn row(id: &str, refresh: &str, created_at_ms: u64, expires_at_ms: u64) -> EntrySession {
        EntrySession {
            id: id.to_owned(),
            refresh_hash: crate::entry::auth::sha256_hex(refresh.as_bytes()),
            csrf: "cc".repeat(32),
            principal_id: "00".repeat(16),
            workspace: "07".repeat(16),
            role: Role::Operator,
            epoch: 1,
            expires_at_ms,
            created_at_ms,
        }
    }

    #[test]
    fn the_session_store_is_bounded_and_evicts_expired_first() {
        let dir = TempDir::new("entry-sessions-cap");
        let store = EntrySessions::open(&dir).expect("an empty store");
        let now = 1_000;
        // One expired row and 16 live ones: the expired row goes first, then the oldest live row
        // when the 17th arrives.
        store.insert(row("00", "expired", 1, now), now).unwrap();
        for index in 0..16u64 {
            let id = format!("{:02x}", index + 1);
            store
                .insert(row(&id, &format!("live-{index}"), 1, now + 100_000), now)
                .unwrap();
        }
        assert_eq!(store.rows().len(), MAX_ROWS);
        assert!(
            !store.rows().iter().any(|row| row.id == "00"),
            "the expired row is evicted first"
        );
        assert!(store.rows().iter().any(|row| row.id == "01"));
    }

    #[cfg(unix)]
    #[test]
    fn the_session_store_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("entry-sessions-private");
        let store = EntrySessions::open(&dir).expect("an empty store");
        store.insert(row("01", "refresh", 1, 10), 1).unwrap();
        let path = dir.join(SESSIONS_FILE);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "a refresh hash is a credential");

        // A file someone widened is refused on open, never silently re-used.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            EntrySessions::open(&dir),
            Err(SessionStoreError::Unusable(_))
        ));
    }

    #[test]
    fn the_refresh_cookie_rotates_once_and_the_old_one_dies_after_the_grace_window() {
        let dir = TempDir::new("entry-sessions-rotate");
        let store = EntrySessions::open(&dir).expect("an empty store");
        let now = 1_000;
        store.insert(row("01", "first", 1, 100_000), now).unwrap();

        let first_hash = crate::entry::auth::sha256_hex(b"first");
        let first = store
            .rotate(&first_hash, "second", now)
            .expect("the current token rotates");
        let rotated = first.refresh.expect("a new refresh token");
        assert_ne!(rotated, "first");
        assert!(store.is_current(&crate::entry::auth::sha256_hex(rotated.as_bytes())));

        // The old token inside the grace window resolves to the row but rotates nothing.
        let shared = store
            .rotate(&first_hash, "third", now + 1)
            .expect("the old token is still in grace");
        assert!(shared.refresh.is_none());
        assert_eq!(shared.session.id, "01");

        // One millisecond past the grace window it is gone.
        let after = now + 1 + REFRESH_GRACE_MS;
        assert_eq!(
            store.rotate(&first_hash, "fourth", after),
            Err(RefreshRefusal::Unknown)
        );
        // And the token that replaced it still works.
        let rotated_hash = crate::entry::auth::sha256_hex(rotated.as_bytes());
        assert!(store.rotate(&rotated_hash, "fifth", after).is_ok());
    }

    #[test]
    fn a_refresh_row_survives_a_restart() {
        let dir = TempDir::new("entry-sessions-restart");
        {
            let store = EntrySessions::open(&dir).expect("an empty store");
            store.insert(row("01", "first", 1, 100_000), 1).unwrap();
        }
        let store = EntrySessions::open(&dir).expect("the store reopens");
        assert_eq!(store.rows().len(), 1);
        assert!(store
            .resolve(&crate::entry::auth::sha256_hex(b"first"), 2)
            .is_ok());
    }
}
