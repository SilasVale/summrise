//! The control role's hosted stores: the workspace record, the device registry, the
//! permanent-token store, and the enrollment codes and joins the console used to host.
//!
//! One control device hosts these under a single-writer lock (C5b M3, ruling L2): the
//! lock is an advisory OS lock on `<data>/control.lock` (`File::try_lock`, the serving
//! app's `lock.rs` shape), taken at open. A second instance on the same data directory is
//! refused at startup, and two control devices are never both writable — double-hosting
//! one epoch is the split-brain the lock exists to refuse. The kernel releases the lock
//! when the handle closes, including on a crash, so a stale lock file left by a dead
//! holder never keeps the next start out.
//!
//! The on-disk shapes mirror the console's (`workspace.json`, `tokens.json`) field for
//! field where the console already persists them, so a data directory can move to the
//! control device without a format conversion; fields the control role does not yet
//! read are dropped on its next write, the same rolling-upgrade caveat the console's
//! own stored shapes carry. A malformed hosted file refuses the open whole: unlike the
//! console's first-start workspace, the control role never quarantines and remints —
//! a reminted workspace id under a live epoch subkey would be a second authority.
//!
//! Writes are atomic (temporary file, then rename) and private (0600 on Unix), the
//! token and revocation precedents' shape.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// The hosted workspace record's file, the console's name for the same fact.
pub(crate) const WORKSPACE_FILE: &str = "workspace.json";
/// The permanent-token store's file, the console's name for the same fact.
pub(crate) const TOKENS_FILE: &str = "tokens.json";
/// The device registry this role hosts.
pub(crate) const DEVICES_FILE: &str = "control-devices.json";
/// The one-time enrollment codes this role hosts.
pub(crate) const CODES_FILE: &str = "control-codes.json";
/// The pending joins this role hosts.
pub(crate) const JOINS_FILE: &str = "control-joins.json";
/// The single-writer lock file.
pub(crate) const LOCK_FILE: &str = "control.lock";

/// Why the hosted store refused an open or a write. The file role is named, never a
/// record's contents: an operator stderr line may carry it, a wire answer never does.
#[derive(Debug)]
pub(crate) enum StoreError {
    /// Another control instance already holds this data directory.
    Locked,
    /// A hosted file could not be read.
    Unreadable {
        /// The file's role.
        file: &'static str,
        /// The OS error.
        source: io::Error,
    },
    /// A hosted file exists but is not a file this role wrote.
    Malformed {
        /// The file's role.
        file: &'static str,
    },
    /// A hosted file could not be written.
    Unwritable {
        /// The file's role.
        file: &'static str,
        /// The OS error.
        source: io::Error,
    },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Locked => f.write_str("another control instance holds this data directory"),
            StoreError::Unreadable { file, source } => write!(f, "cannot read {file}: {source}"),
            StoreError::Malformed { file } => write!(f, "the hosted file {file} is malformed"),
            StoreError::Unwritable { file, source } => {
                write!(f, "cannot write {file}: {source}")
            }
        }
    }
}

impl std::error::Error for StoreError {}

/// The role ladder a hosted member or token acts under; the wire names are the spec's.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ControlRole {
    /// Visibility only.
    Member,
    /// May call services it is granted.
    Operator,
    /// Administers members, tokens and policy.
    Admin,
}

impl ControlRole {
    /// Whether this role may invoke a device service.
    pub(crate) fn may_call_services(self) -> bool {
        self >= ControlRole::Operator
    }

    /// This role as the portable assertion's claim.
    pub(crate) fn claim_role(self) -> summrise_protocol::Role {
        match self {
            ControlRole::Member => summrise_protocol::Role::Member,
            ControlRole::Operator => summrise_protocol::Role::Operator,
            ControlRole::Admin => summrise_protocol::Role::Admin,
        }
    }
}

/// The workspace profile: `Open` admits same-workspace calls by default, `Strict`
/// needs a recorded grant for the target device. Mirrors the console's stored enum.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ControlPolicy {
    /// Same-workspace members are callable by default.
    #[default]
    Open,
    /// Same-workspace members need an explicit grant.
    Strict,
}

impl ControlPolicy {
    /// The default profile for a workspace with `principals` principals.
    pub(crate) fn default_for(principals: usize) -> Self {
        if principals <= 1 {
            Self::Open
        } else {
            Self::Strict
        }
    }

    /// Whether the profile admits a same-workspace call.
    pub(crate) fn permits(self, same_workspace: bool, explicit_grant: bool) -> bool {
        same_workspace && (matches!(self, Self::Open) || explicit_grant)
    }
}

/// One persisted member of the hosted workspace.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredMember {
    /// The principal id, 32 lowercase hex.
    pub(crate) principal: String,
    /// The member's role.
    pub(crate) role: ControlRole,
    /// When the member joined, Unix milliseconds.
    pub(crate) joined_at_ms: u64,
    /// A display label; never an authority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) label: Option<String>,
}

fn one_principal() -> usize {
    1
}

fn one_epoch() -> u64 {
    1
}

/// The hosted workspace record: the console's `StoredWorkspace` shape, narrowed to the
/// fields the mint duties read. `grant_epoch` is the revocation counter every token,
/// grant and assertion is minted under.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredWorkspace {
    /// The workspace id, 32 lowercase hex.
    pub(crate) id: String,
    /// The human label.
    pub(crate) name: String,
    /// The profile an admin set explicitly; absent computes the principal-count default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) policy: Option<ControlPolicy>,
    /// How many distinct principals have joined.
    #[serde(default = "one_principal")]
    pub(crate) principals: usize,
    /// Device ids an admin has explicitly granted to workspace members.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) granted: Vec<String>,
    /// The grant epoch: a membership or device-removal event increments it.
    #[serde(default = "one_epoch")]
    pub(crate) grant_epoch: u64,
    /// The member list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) members: Vec<StoredMember>,
}

impl StoredWorkspace {
    /// A fresh hosted workspace at the first epoch, under a minted id.
    pub(crate) fn fresh(id: String, name: String) -> Self {
        StoredWorkspace {
            id,
            name,
            policy: None,
            principals: 1,
            granted: Vec::new(),
            grant_epoch: 1,
            members: Vec::new(),
        }
    }

    /// How many distinct principals have joined, by the persisted count or the roster.
    pub(crate) fn principal_count(&self) -> usize {
        if self.members.is_empty() {
            self.principals.max(1)
        } else {
            self.members.len().max(1)
        }
    }

    /// The profile in force: an explicit choice, else the principal-count default.
    pub(crate) fn effective_policy(&self) -> ControlPolicy {
        self.policy
            .unwrap_or_else(|| ControlPolicy::default_for(self.principal_count()))
    }

    /// Whether the workspace records an explicit grant for `device_id`.
    pub(crate) fn has_grant(&self, device_id: &str) -> bool {
        self.granted.iter().any(|granted| granted == device_id)
    }

    /// Whether a same-workspace call to `device_id` may proceed under the profile.
    pub(crate) fn permits_device(&self, device_id: &str) -> bool {
        self.effective_policy()
            .permits(true, self.has_grant(device_id))
    }

    /// Raise the grant epoch by one and return it: the revocation act every stale
    /// credential then fails against.
    pub(crate) fn bump_epoch(&mut self) -> u64 {
        self.grant_epoch = self.grant_epoch.saturating_add(1);
        self.grant_epoch
    }
}

/// One device in the hosted registry: what enrollment recorded, and no more.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredDevice {
    /// The device id, 64 lowercase hex.
    pub(crate) id: String,
    /// The operator's label, when one was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    /// The device's mesh peer key, 64 lowercase hex.
    pub(crate) peer_key: String,
    /// When the device enrolled, Unix milliseconds.
    pub(crate) created_at_ms: u64,
}

/// One permanent token record: the console's persisted shape, hashed secret only.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredToken {
    /// The record id; revocation names it. It is not a credential.
    pub id: String,
    /// The operator's label.
    pub name: String,
    /// The one device the token may reach; empty on an aggregate token.
    pub device_id: String,
    /// The devices an aggregate token may reach; absent on a device token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_ids: Option<Vec<String>>,
    /// The registry tools the minted grant may name.
    pub tools: Vec<String>,
    /// The operator's signed consent to destructive tools under this token.
    pub allow_destructive: bool,
    /// When the token was created, Unix milliseconds.
    pub created_at_ms: u64,
    /// When the token stops being a credential; absent means it never does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    /// When the token last authenticated a call; absent until it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_ms: Option<u64>,
    /// The owning workspace, as canonical lowercase hex.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_hex: Option<String>,
    /// SHA-256 of the token secret, 64 lowercase hex. The plaintext is never stored.
    pub hash: String,
    /// The workspace grant epoch this token was minted under; absent is legacy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_epoch: Option<u64>,
    /// The role this bearer acts under; absent is a legacy token, admitted as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<ControlRole>,
}

impl StoredToken {
    /// The devices this token may reach: the recorded list, else the single device.
    pub(crate) fn reached_devices(&self) -> Vec<String> {
        match &self.device_ids {
            Some(ids) => ids.clone(),
            None => vec![self.device_id.clone()],
        }
    }

    /// Whether the token is live at `now_ms` under the workspace epoch: not expired,
    /// and not minted under an older epoch (a legacy row without one is admitted).
    pub(crate) fn is_live(&self, now_ms: u64, grant_epoch: u64) -> bool {
        if self.expires_at_ms.is_some_and(|expires| now_ms >= expires) {
            return false;
        }
        if let Some(epoch) = self.grant_epoch {
            if epoch != grant_epoch {
                return false;
            }
        }
        true
    }
}

/// Hash one token secret the way the store persists it: SHA-256, lowercase hex.
pub(crate) fn token_hash(secret: &str) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(secret.as_bytes());
    crate::control::hex_encode(&digest)
}

/// One one-time enrollment code, by its hash: the plaintext is shown once, never stored.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredCode {
    /// SHA-256 of the code, 64 lowercase hex.
    pub(crate) hash: String,
    /// The device this code enrolls, when the code was minted for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) device_id: Option<String>,
    /// When the code was minted, Unix milliseconds.
    pub(crate) created_at_ms: u64,
    /// When the code stops being spendable, Unix milliseconds.
    pub(crate) expires_at_ms: u64,
}

/// One pending join: a principal asking to enroll a device, held until spent or refused.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredJoin {
    /// The joining principal, 32 lowercase hex.
    pub(crate) principal: String,
    /// The device the join would enroll, 64 lowercase hex.
    pub(crate) device_id: String,
    /// When the join was recorded, Unix milliseconds.
    pub(crate) created_at_ms: u64,
}

/// The single-writer lock: an advisory OS lock on `<data>/control.lock`, released when
/// the handle closes (including on a crash, which is why the file's existence is not the
/// lock).
struct LockGuard {
    _file: fs::File,
}

/// The hosted stores and the directory they live in. Opening acquires the lock first;
/// every mutation persists its own file before returning, so a fact reported as done
/// is a fact a restart still holds.
pub(crate) struct ControlStore {
    data: PathBuf,
    _lock: LockGuard,
    workspace: StoredWorkspace,
    devices: BTreeMap<String, StoredDevice>,
    tokens: BTreeMap<String, StoredToken>,
    codes: BTreeMap<String, StoredCode>,
    joins: BTreeMap<String, StoredJoin>,
}

impl ControlStore {
    /// Open the hosted stores under `data`, acquiring the single-writer lock.
    ///
    /// An absent workspace file mints and persists a fresh workspace (the console's
    /// first-start shape, minus its quarantine: there is no second authority to fall
    /// back to here). Any other hosted file that exists but does not parse refuses
    /// the open whole.
    pub(crate) fn open(data: &Path) -> Result<ControlStore, StoreError> {
        fs::create_dir_all(data).map_err(|source| StoreError::Unwritable {
            file: "the control data directory",
            source,
        })?;
        let lock_path = data.join(LOCK_FILE);
        let lock_file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|source| StoreError::Unwritable {
                file: "the control lock file",
                source,
            })?;
        match lock_file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Err(StoreError::Locked),
            Err(std::fs::TryLockError::Error(source)) => {
                return Err(StoreError::Unwritable {
                    file: "the control lock file",
                    source,
                })
            }
        }
        // The lock is authoritative; the recorded pid is a courtesy for the operator
        // reading a refused second start. A write failure does not fail the open.
        let _ = lock_file.set_len(0);
        let _ = writeln!(&lock_file, "{}", std::process::id());
        let lock = LockGuard { _file: lock_file };
        let store = ControlStore::load(data, lock)?;
        Ok(store)
    }

    fn load(data: &Path, lock: LockGuard) -> Result<ControlStore, StoreError> {
        let workspace_path = data.join(WORKSPACE_FILE);
        let workspace =
            match read_json::<StoredWorkspace>(&workspace_path, "the hosted workspace file")? {
                Some(workspace) => workspace,
                None => {
                    let fresh = StoredWorkspace::fresh(
                        crate::entry::auth::random_hex(16),
                        "control workspace".to_owned(),
                    );
                    write_json_atomic(&workspace_path, "the hosted workspace file", &fresh)?;
                    fresh
                }
            };
        let devices =
            read_map::<String, StoredDevice>(&data.join(DEVICES_FILE), "the hosted devices file")?;
        // tokens.json keeps the console's bare-list shape (its loader reads a list), so
        // the file itself moves between the two hosts unchanged.
        let token_list =
            read_json::<Vec<StoredToken>>(&data.join(TOKENS_FILE), "the hosted tokens file")?
                .unwrap_or_default();
        let tokens = token_list
            .into_iter()
            .map(|token| (token.id.clone(), token))
            .collect();
        let codes =
            read_map::<String, StoredCode>(&data.join(CODES_FILE), "the hosted codes file")?;
        let joins =
            read_map::<String, StoredJoin>(&data.join(JOINS_FILE), "the hosted joins file")?;
        Ok(ControlStore {
            data: data.to_path_buf(),
            _lock: lock,
            workspace,
            devices,
            tokens,
            codes,
            joins,
        })
    }

    /// The hosted workspace record.
    pub(crate) fn workspace(&self) -> &StoredWorkspace {
        &self.workspace
    }

    /// Persist the workspace record as it now stands.
    pub(crate) fn save_workspace(&self) -> Result<(), StoreError> {
        write_json_atomic(
            &self.data.join(WORKSPACE_FILE),
            "the hosted workspace file",
            &self.workspace,
        )
    }

    /// Raise the workspace grant epoch, persist it, and return the new epoch.
    pub(crate) fn bump_epoch(&mut self) -> Result<u64, StoreError> {
        let epoch = self.workspace.bump_epoch();
        self.save_workspace()?;
        Ok(epoch)
    }

    /// Record (or replace) one enrolled device and persist the registry.
    pub(crate) fn register_device(&mut self, device: StoredDevice) -> Result<(), StoreError> {
        self.devices.insert(device.id.clone(), device);
        write_json_atomic(
            &self.data.join(DEVICES_FILE),
            "the hosted devices file",
            &self.devices,
        )
    }

    /// One hosted device by id.
    pub(crate) fn device(&self, id: &str) -> Option<&StoredDevice> {
        self.devices.get(id)
    }

    /// Persist the token store in the console's bare-list file shape.
    fn save_tokens(&self) -> Result<(), StoreError> {
        let list: Vec<&StoredToken> = self.tokens.values().collect();
        write_json_atomic(
            &self.data.join(TOKENS_FILE),
            "the hosted tokens file",
            &list,
        )
    }

    /// Record one permanent token and persist the store.
    pub(crate) fn insert_token(&mut self, token: StoredToken) -> Result<(), StoreError> {
        self.tokens.insert(token.id.clone(), token);
        self.save_tokens()
    }

    /// Withdraw one token by id; whether one was there to withdraw.
    pub(crate) fn revoke_token(&mut self, id: &str) -> Result<bool, StoreError> {
        let removed = self.tokens.remove(id).is_some();
        if removed {
            self.save_tokens()?;
        }
        Ok(removed)
    }

    /// The live token a presented secret authenticates, if any: the secret is hashed
    /// and compared to the stored hash, and a stale-epoch or expired record is no
    /// credential. The bearer query stays online (the M3 stance): this lookup is the
    /// whole of it.
    pub(crate) fn authenticate(&self, secret: &str, now_ms: u64) -> Option<&StoredToken> {
        let hash = token_hash(secret);
        self.tokens
            .values()
            .find(|token| token.hash == hash && token.is_live(now_ms, self.workspace.grant_epoch))
    }

    /// Record one enrollment code by its hash and persist the codes.
    pub(crate) fn put_code(&mut self, code: StoredCode) -> Result<(), StoreError> {
        self.codes.insert(code.hash.clone(), code);
        write_json_atomic(
            &self.data.join(CODES_FILE),
            "the hosted codes file",
            &self.codes,
        )
    }

    /// Spend one enrollment code: present, unexpired, and removed persistently, so a
    /// code works once. Expiry is judged at `now_ms`.
    pub(crate) fn take_code(&mut self, hash: &str, now_ms: u64) -> Result<bool, StoreError> {
        let live = self
            .codes
            .get(hash)
            .is_some_and(|code| now_ms < code.expires_at_ms);
        if self.codes.remove(hash).is_some() {
            write_json_atomic(
                &self.data.join(CODES_FILE),
                "the hosted codes file",
                &self.codes,
            )?;
        }
        Ok(live)
    }

    /// Record one pending join and persist the joins.
    pub(crate) fn put_join(&mut self, id: &str, join: StoredJoin) -> Result<(), StoreError> {
        self.joins.insert(id.to_owned(), join);
        write_json_atomic(
            &self.data.join(JOINS_FILE),
            "the hosted joins file",
            &self.joins,
        )
    }

    /// Take one pending join out, persistently; the join returns only once.
    pub(crate) fn take_join(&mut self, id: &str) -> Result<Option<StoredJoin>, StoreError> {
        let taken = self.joins.remove(id);
        if taken.is_some() {
            write_json_atomic(
                &self.data.join(JOINS_FILE),
                "the hosted joins file",
                &self.joins,
            )?;
        }
        Ok(taken)
    }
}

/// Read and decode one hosted file; `None` only when it is absent.
fn read_json<T: serde::de::DeserializeOwned>(
    path: &Path,
    file: &'static str,
) -> Result<Option<T>, StoreError> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| StoreError::Malformed { file }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(StoreError::Unreadable { file, source }),
    }
}

/// Read one hosted map file (the tokens file is the one bare list, read separately).
fn read_map<K: Ord + serde::de::DeserializeOwned, V: serde::de::DeserializeOwned>(
    path: &Path,
    file: &'static str,
) -> Result<BTreeMap<K, V>, StoreError> {
    Ok(read_json(path, file)?.unwrap_or_default())
}

/// Write one hosted file atomically: a private temporary beside it, renamed over it.
/// The temporary never survives a successful write.
pub(crate) fn write_json_atomic<T: serde::Serialize>(
    path: &Path,
    file: &'static str,
    value: &T,
) -> Result<(), StoreError> {
    let bytes = serde_json::to_vec(value).map_err(|_| StoreError::Malformed { file })?;
    let tmp = path.with_extension("tmp");
    let write = (|| -> io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut handle = options.open(&tmp)?;
        use io::Write as _;
        handle.write_all(&bytes)?;
        handle.flush()
    })();
    if let Err(source) = write {
        let _ = fs::remove_file(&tmp);
        return Err(StoreError::Unwritable { file, source });
    }
    fs::rename(&tmp, path).map_err(|source| {
        let _ = fs::remove_file(&tmp);
        StoreError::Unwritable { file, source }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_with(epoch: u64) -> StoredWorkspace {
        StoredWorkspace {
            id: "a".repeat(32),
            name: "test workspace".to_owned(),
            policy: Some(ControlPolicy::Strict),
            principals: 2,
            granted: vec!["dev-1".to_owned()],
            grant_epoch: epoch,
            members: vec![StoredMember {
                principal: "b".repeat(32),
                role: ControlRole::Admin,
                joined_at_ms: 1,
                label: None,
            }],
        }
    }

    #[test]
    fn a_second_instance_on_one_directory_is_refused_until_the_first_drops() {
        let dir = crate::test_support::TempDir::new("control-lock");
        let first = ControlStore::open(dir.as_ref()).expect("the first instance opens");
        assert!(
            matches!(ControlStore::open(dir.as_ref()), Err(StoreError::Locked)),
            "one control device per data directory"
        );
        drop(first);
        assert!(
            ControlStore::open(dir.as_ref()).is_ok(),
            "the lock releases with the holder"
        );
    }

    #[test]
    fn a_stale_lock_file_left_by_a_crashed_holder_does_not_refuse_a_new_store() {
        let dir = crate::test_support::TempDir::new("control-stale-lock");
        // A crashed holder leaves the lock file behind with no live owner. The kernel
        // lock, not the file's existence, is what says the directory is held.
        std::fs::write(dir.join(LOCK_FILE), b"999999\n").expect("a stale lock file");
        assert!(
            ControlStore::open(dir.as_ref()).is_ok(),
            "an unheld lock file is not a holder"
        );
    }

    #[test]
    fn hosted_facts_persist_across_a_reopen_and_a_code_spends_once() {
        let dir = crate::test_support::TempDir::new("control-persist");
        let now = 1_700_000_000_000;
        {
            let mut store = ControlStore::open(dir.as_ref()).expect("opens");
            store.workspace = workspace_with(3);
            store.save_workspace().expect("the workspace persists");
            store
                .register_device(StoredDevice {
                    id: "dev-1".to_owned(),
                    name: Some("laptop".to_owned()),
                    peer_key: "c".repeat(64),
                    created_at_ms: now,
                })
                .expect("the device persists");
            store
                .insert_token(StoredToken {
                    id: "tok-1".to_owned(),
                    name: "ci".to_owned(),
                    device_id: "dev-1".to_owned(),
                    device_ids: None,
                    tools: vec!["state.get".to_owned()],
                    allow_destructive: false,
                    created_at_ms: now,
                    expires_at_ms: None,
                    last_used_ms: None,
                    owner_hex: Some("a".repeat(32)),
                    hash: token_hash("the-secret"),
                    grant_epoch: Some(3),
                    role: Some(ControlRole::Operator),
                })
                .expect("the token persists");
            store
                .put_code(StoredCode {
                    hash: token_hash("enroll-code"),
                    device_id: None,
                    created_at_ms: now,
                    expires_at_ms: now + 60_000,
                })
                .expect("the code persists");
            store
                .put_join(
                    "join-1",
                    StoredJoin {
                        principal: "b".repeat(32),
                        device_id: "dev-1".to_owned(),
                        created_at_ms: now,
                    },
                )
                .expect("the join persists");
        }
        let mut store = ControlStore::open(dir.as_ref()).expect("reopens");
        let workspace = store.workspace();
        assert_eq!(workspace.id, "a".repeat(32));
        assert_eq!(workspace.grant_epoch, 3);
        assert_eq!(workspace.effective_policy(), ControlPolicy::Strict);
        assert!(workspace.permits_device("dev-1"));
        assert!(!workspace.permits_device("dev-2"));
        assert_eq!(
            store.device("dev-1").expect("device").peer_key,
            "c".repeat(64)
        );
        let token = store
            .authenticate("the-secret", now)
            .expect("the bearer authenticates online");
        assert_eq!(token.id, "tok-1");
        assert!(store.authenticate("wrong", now).is_none());
        // The epoch bump revokes the epoch-3 token on the very next read.
        assert_eq!(store.bump_epoch().expect("bump"), 4);
        assert!(
            store.authenticate("the-secret", now).is_none(),
            "a stale-epoch token is no credential"
        );
        // A code spends exactly once, inside its window.
        assert!(store
            .take_code(&token_hash("enroll-code"), now + 1)
            .expect("take"));
        assert!(!store
            .take_code(&token_hash("enroll-code"), now + 1)
            .expect("take again"));
        // A join leaves the store the first time it is taken.
        assert!(store.take_join("join-1").expect("take").is_some());
        assert!(store.take_join("join-1").expect("take again").is_none());
        assert!(store.revoke_token("tok-1").expect("revoke"));
        assert!(!store.revoke_token("tok-1").expect("revoke again"));
    }

    #[test]
    fn a_malformed_hosted_file_refuses_the_open_whole() {
        let dir = crate::test_support::TempDir::new("control-malformed");
        std::fs::write(dir.join(WORKSPACE_FILE), b"not json").expect("planted");
        assert!(
            matches!(
                ControlStore::open(dir.as_ref()),
                Err(StoreError::Malformed { .. })
            ),
            "the authority never remints over a damaged file"
        );
        // The failed open released the lock: fixing the file opens cleanly.
        std::fs::remove_file(dir.join(WORKSPACE_FILE)).expect("removed");
        assert!(ControlStore::open(dir.as_ref()).is_ok());
    }

    #[test]
    fn an_expired_code_and_token_do_not_authenticate() {
        let dir = crate::test_support::TempDir::new("control-expired");
        let now = 1_700_000_000_000;
        let mut store = ControlStore::open(dir.as_ref()).expect("opens");
        store
            .put_code(StoredCode {
                hash: token_hash("old-code"),
                device_id: None,
                created_at_ms: now - 120_000,
                expires_at_ms: now - 1,
            })
            .expect("the code persists");
        assert!(!store.take_code(&token_hash("old-code"), now).expect("take"));
        store
            .insert_token(StoredToken {
                id: "tok-old".to_owned(),
                name: "old".to_owned(),
                device_id: "dev-1".to_owned(),
                device_ids: None,
                tools: vec![],
                allow_destructive: false,
                created_at_ms: now - 120_000,
                expires_at_ms: Some(now - 1),
                last_used_ms: None,
                owner_hex: None,
                hash: token_hash("old-secret"),
                grant_epoch: None,
                role: None,
            })
            .expect("the token persists");
        assert!(store.authenticate("old-secret", now).is_none());
    }
}
