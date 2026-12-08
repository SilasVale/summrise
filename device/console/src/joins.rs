//! Join codes: the one-time proof that lets one principal join a workspace.
//!
//! A code is minted by an admin over an authenticated session and carries the role the join will
//! hold. Only `member` and `operator` may be minted: `admin` stays the operator token's gift. A code
//! lives fifteen minutes and is spent by the join that uses it.
//!
//! The file is `<data>/join-codes.json`, deliberately **not** `codes.json`: an older console must
//! never be able to spend a join code as a device enrollment code, or the reverse. As with enrollment
//! codes, only `sha256(code)` is persisted, by the credential writer (0600, no recovery copy) - a
//! spent code must not come back from a `.bak`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::auth::random_32;
use crate::config::{self, StartupError};
use crate::hash;
use crate::hex;
use crate::store;
use crate::workspace::{Role, WorkspaceId};

/// How long a freshly minted join code stays usable.
pub(crate) const JOIN_TTL_MS: u64 = 15 * 60 * 1000;

/// The join-code file's name under the data directory.
const JOIN_CODES_FILE: &str = "join-codes.json";

/// At most this many unspent, unexpired join codes may exist at once.
const MAX_OUTSTANDING_CODES: usize = 16;

/// One code on disk: its hash, never the code itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredJoinCode {
    /// SHA-256 of the issued code, 64 lowercase hex characters.
    code_hash: String,
    /// The role the join will hold. Never `admin` from a minted code.
    role: Role,
    /// When the code stops being usable, in Unix milliseconds.
    expires_at_ms: u64,
    /// The issuer, as lowercase hex. A code from another workspace is never spent here.
    #[serde(default)]
    workspace: Option<String>,
    /// A spent code stays as a row but is never accepted again.
    #[serde(default)]
    spent: bool,
}

/// One code in memory, with the workspace that minted it.
#[derive(Clone, Debug)]
struct PendingCode {
    role: Role,
    expires_at_ms: u64,
    owner: String,
    spent: bool,
}

/// Why a code could not be issued.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum IssueError {
    TooMany,
    Storage,
}

/// Why a code could not be redeemed. Every refusal is one bare wire code: no id, role or expiry
/// is disclosed, so a captured code cannot learn which workspace issued it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RedeemError {
    Denied(&'static str),
    Storage,
}

/// The outstanding join codes and the file they are persisted to.
pub(crate) struct JoinCodes {
    path: PathBuf,
    data: PathBuf,
    codes: BTreeMap<String, PendingCode>,
}

impl JoinCodes {
    /// Load `<data>/join-codes.json`, starting with no codes if the file is absent or damaged.
    pub(crate) fn load(data: &Path) -> Result<JoinCodes, StartupError> {
        store::create_data_dir(data).map_err(|source| StartupError::DataDirectory {
            path: data.to_path_buf(),
            source,
        })?;
        let path = data.join(JOIN_CODES_FILE);
        config::check_private_file("join codes", &path)?;
        let rows: Vec<StoredJoinCode> = match store::read_json_with_backup(&path) {
            Ok(Some((rows, _))) => rows,
            Ok(None) => Vec::new(),
            Err(_) => {
                let _ = store::quarantine(&path);
                Vec::new()
            }
        };
        let mut codes = BTreeMap::new();
        for row in rows {
            let Some(owner) = canonical_owner(row.workspace.as_deref().unwrap_or("")) else {
                continue;
            };
            codes.insert(
                row.code_hash,
                PendingCode {
                    role: row.role,
                    expires_at_ms: row.expires_at_ms,
                    owner,
                    spent: row.spent,
                },
            );
        }
        Ok(JoinCodes {
            path,
            data: data.to_path_buf(),
            codes,
        })
    }

    /// Mint a one-time code for `workspace` carrying `role` and return it with its expiry.
    pub(crate) fn issue(
        &mut self,
        now_ms: u64,
        workspace: &WorkspaceId,
        role: Role,
    ) -> Result<(String, u64), IssueError> {
        self.codes
            .retain(|_, pending| !pending.spent && pending.expires_at_ms > now_ms);
        if self.codes.len() >= MAX_OUTSTANDING_CODES {
            return Err(IssueError::TooMany);
        }
        let code = hex::encode(&random_32());
        let expires_at_ms = now_ms.saturating_add(JOIN_TTL_MS);
        let mut next = self.codes.clone();
        next.insert(
            hash_code(&code),
            PendingCode {
                role,
                expires_at_ms,
                owner: workspace.as_hex(),
                spent: false,
            },
        );
        self.persist(&next).map_err(|_| IssueError::Storage)?;
        self.codes = next;
        Ok((code, expires_at_ms))
    }

    /// Redeem `code` in `workspace`, returning the role it was minted for.
    ///
    /// A foreign, expired, spent or unknown code gets the same bare refusal, and the row is left
    /// untouched: a refusal never burns a code and never names a workspace.
    pub(crate) fn redeem(
        &mut self,
        code: &str,
        now_ms: u64,
        workspace: &WorkspaceId,
    ) -> Result<Role, RedeemError> {
        let key = hash_code(code);
        let pending = self
            .codes
            .get(&key)
            .ok_or(RedeemError::Denied("join_code_denied"))?;
        if pending.spent || pending.expires_at_ms <= now_ms || pending.owner != workspace.as_hex() {
            return Err(RedeemError::Denied("join_code_denied"));
        }
        let role = pending.role;
        let mut next = self.codes.clone();
        if let Some(pending) = next.get_mut(&key) {
            pending.spent = true;
        }
        self.persist(&next).map_err(|_| RedeemError::Storage)?;
        self.codes = next;
        Ok(role)
    }

    fn persist(&self, codes: &BTreeMap<String, PendingCode>) -> std::io::Result<()> {
        let rows: Vec<StoredJoinCode> = codes
            .iter()
            .map(|(code_hash, pending)| StoredJoinCode {
                code_hash: code_hash.clone(),
                role: pending.role,
                expires_at_ms: pending.expires_at_ms,
                workspace: Some(pending.owner.clone()),
                spent: pending.spent,
            })
            .collect();
        store::write_json_atomic_without_backup(&self.path, &rows)
    }

    /// Only used at load; kept as a method so a future route can read the data dir without a cache.
    #[allow(dead_code)]
    pub(crate) fn data(&self) -> &Path {
        &self.data
    }
}

fn hash_code(code: &str) -> String {
    hash::sha256_hex(code.as_bytes())
}

fn canonical_owner(raw: &str) -> Option<String> {
    if raw.len() != 32 || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(raw.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;

    fn tempdir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("summrise-joins-{}-{}", std::process::id(), tag))
    }

    #[test]
    fn a_code_is_one_time_and_workspace_bound() {
        let dir = tempdir("one-time");
        let _ = std::fs::create_dir_all(&dir);
        let here = Workspace::fixture(1).id;
        let other = Workspace::fixture(2).id;
        let mut codes = JoinCodes::load(&dir).expect("the file loads");
        let (code, _) = codes.issue(1_000, &here, Role::Operator).expect("a code");
        assert_eq!(
            codes.redeem(&code, 1_001, &other),
            Err(RedeemError::Denied("join_code_denied")),
            "a foreign workspace cannot spend it"
        );
        assert_eq!(codes.redeem(&code, 1_002, &here), Ok(Role::Operator));
        assert_eq!(
            codes.redeem(&code, 1_003, &here),
            Err(RedeemError::Denied("join_code_denied")),
            "one-time"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_expired_code_is_refused() {
        let dir = tempdir("expired");
        let _ = std::fs::create_dir_all(&dir);
        let here = Workspace::fixture(1).id;
        let mut codes = JoinCodes::load(&dir).expect("the file loads");
        let (code, _) = codes.issue(1_000, &here, Role::Member).expect("a code");
        assert_eq!(
            codes.redeem(&code, 1_000 + JOIN_TTL_MS, &here),
            Err(RedeemError::Denied("join_code_denied"))
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
