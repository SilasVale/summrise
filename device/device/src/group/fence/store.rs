//! The hostless state store: `<data>/group-hostless/v1/ledger.json`, one atomic
//! owner-only JSON document holding the genesis fence, every stored fence copy and
//! every stored operation.
//!
//! The document is deliberately the **records**, not a derived snapshot: canonical
//! state is recomputed by [`Ledger::resolve`]/[`Ledger::live`] on load, so the store
//! can never disagree with the chain rules and re-fold works after a restart (a
//! pending fence, a losing branch or an applied admin fence that is later retracted
//! all survive as records). No anchor private key or anchor seed is ever written
//! here — only the signed snapshots carry the anchor public key.
//!
//! The `group-hostless/v1/` path and the document's format/version marker are a new
//! namespace: the old host authority files (`control/group.json`, `group.json`,
//! `control/*`, `role.json`) are never read as authority. A committed file is either
//! the old document or the new one, never a partial write: bytes land in a private
//! random sibling and are renamed into place after `sync_all`.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::chain::Ledger;
use super::model::{FenceRecord, OpRecord};

/// First path component of the hostless namespace under a device's data directory.
pub const HOSTLESS_NAMESPACE: &str = "group-hostless";
/// Version directory under [`HOSTLESS_NAMESPACE`]; this is the on-disk schema marker.
pub const HOSTLESS_VERSION_DIR: &str = "v1";
/// The single committed document inside the version directory.
pub const LEDGER_FILE: &str = "ledger.json";
/// Format marker required inside the document so a foreign JSON file is never opened
/// as a ledger even if it happens to sit at the expected path.
pub const LEDGER_FORMAT: &str = "summrise-hostless-group";
/// Document schema version; must match [`HOSTLESS_VERSION_DIR`].
pub const LEDGER_VERSION: u32 = 1;

/// Why a hostless store operation failed.
#[derive(Debug)]
pub enum StoreError {
    /// File-system failure while reading or writing the document.
    Io(io::Error),
    /// The committed document is malformed, foreign or fails a record envelope check.
    /// A corrupt store is a closed error, never a silent reset of group state.
    Corrupt(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "hostless store I/O error: {error}"),
            Self::Corrupt(detail) => write!(formatter, "hostless store is corrupt: {detail}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// A handle to one device's hostless state namespace (`<data>/group-hostless/v1/`).
#[derive(Clone, Debug)]
pub struct HostlessStore {
    namespace: PathBuf,
}

impl HostlessStore {
    /// Build the store handle rooted at the device's data directory.
    pub fn new(data_dir: &Path) -> Self {
        Self {
            namespace: data_dir.join(HOSTLESS_NAMESPACE).join(HOSTLESS_VERSION_DIR),
        }
    }

    /// The versioned namespace directory (`<data>/group-hostless/v1`).
    pub fn namespace(&self) -> &Path {
        &self.namespace
    }

    /// The committed document path.
    pub fn ledger_path(&self) -> PathBuf {
        self.namespace.join(LEDGER_FILE)
    }

    /// Load the committed ledger, or `Ok(None)` when this data directory has never
    /// written hostless state. Old host files elsewhere under `<data>` are ignored.
    pub fn load(&self) -> Result<Option<Ledger>, StoreError> {
        let path = self.ledger_path();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(StoreError::Io(error)),
        };
        if let Ok(metadata) = fs::metadata(&path) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = metadata.permissions().mode() & 0o777;
                if mode & 0o077 != 0 {
                    return Err(StoreError::Corrupt(format!(
                        "{} is not owner-only (mode {mode:o})",
                        path.display()
                    )));
                }
            }
            #[cfg(not(unix))]
            let _ = metadata;
        }
        decode_document(&bytes).map(Some)
    }

    /// Atomically replace the committed ledger with `ledger`'s records.
    ///
    /// Encoding is validated first; bytes land in a brand-new private sibling and are
    /// renamed over `ledger.json` only after `sync_all`. A failed write leaves the
    /// previously committed document as the only document.
    pub fn save(&self, ledger: &Ledger) -> Result<(), StoreError> {
        let bytes = encode_document(ledger)?;
        if let Some(parent) = self.namespace.parent() {
            crate::fsutil::create_private_dir(parent)?;
        }
        crate::fsutil::create_private_dir(&self.namespace)?;
        let path = self.ledger_path();
        let (temporary, mut file) = crate::fsutil::create_new_sibling_private(&path)?;
        if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&temporary);
            return Err(StoreError::Io(error));
        }
        drop(file);
        if let Err(error) = fs::rename(&temporary, &path) {
            let _ = fs::remove_file(&temporary);
            return Err(StoreError::Io(error));
        }
        Ok(())
    }
}

/// Wire/document shape of the single ledger file. Only the records are persisted; the
/// canonical snapshot and live reduction are rebuilt from them on load.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LedgerDocument {
    format: String,
    version: u32,
    genesis: FenceRecord,
    fences: Vec<FenceRecord>,
    ops: Vec<OpRecord>,
}

fn encode_document(ledger: &Ledger) -> Result<Vec<u8>, StoreError> {
    let document = LedgerDocument {
        format: LEDGER_FORMAT.to_owned(),
        version: LEDGER_VERSION,
        genesis: ledger.persisted_genesis().clone(),
        fences: ledger.persisted_fences(),
        ops: ledger.persisted_ops(),
    };
    let mut bytes = serde_json::to_vec(&document)
        .map_err(|error| StoreError::Corrupt(format!("cannot encode ledger: {error}")))?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn decode_document(bytes: &[u8]) -> Result<Ledger, StoreError> {
    let document: LedgerDocument = serde_json::from_slice(bytes)
        .map_err(|error| StoreError::Corrupt(format!("ledger.json is not a ledger: {error}")))?;
    if document.format != LEDGER_FORMAT {
        return Err(StoreError::Corrupt(format!(
            "unknown hostless ledger format {:?}",
            document.format
        )));
    }
    if document.version != LEDGER_VERSION {
        return Err(StoreError::Corrupt(format!(
            "unsupported hostless ledger version {}",
            document.version
        )));
    }
    let mut ledger = Ledger::new(document.genesis)
        .map_err(|error| StoreError::Corrupt(format!("invalid genesis: {error}")))?;
    for fence in document.fences {
        ledger
            .insert_fence(fence)
            .map_err(|error| StoreError::Corrupt(format!("invalid stored fence: {error}")))?;
    }
    for op in document.ops {
        ledger
            .insert_op(op)
            .map_err(|error| StoreError::Corrupt(format!("invalid stored operation: {error}")))?;
    }
    Ok(ledger)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::group::fence::codec::{encode_hex, DOMAIN_ADMIN_ACCEPT, DOMAIN_FENCE};
    use crate::group::fence::model::{
        invite_code_hash, sign_invite_witness, FenceKind, FenceReason, GroupPolicy, OpRecord,
        SignatureEntry, Snapshot,
    };
    use crate::test_support::TempDir;
    use ed25519_dalek::SigningKey;
    use serde_json::json;

    const T0: u64 = 1_700_000_000_000;
    const TEST_NONCE: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn dev(seed: u8) -> String {
        encode_hex(&key(seed).verifying_key().to_bytes())
    }

    fn anchor_pub() -> String {
        encode_hex(&key(0xa0).verifying_key().to_bytes())
    }

    fn signed_entries(domain: &str, key: &SigningKey, payload: &[u8]) -> Vec<SignatureEntry> {
        vec![SignatureEntry::sign(key, domain, payload)]
    }

    fn empty_snapshot(name: &str, members: &[String], admins: &[String], epoch: u64) -> Snapshot {
        Snapshot {
            name: name.to_owned(),
            members: {
                let mut ids = members.to_vec();
                ids.sort();
                ids
            },
            admins: {
                let mut ids = admins.to_vec();
                ids.sort();
                ids
            },
            epoch,
            anchor_pubkey: anchor_pub(),
            policy: GroupPolicy::default(),
            tokens: Vec::new(),
            revocations: Vec::new(),
        }
    }

    /// A genesis signed by every given admin (one or more), with optional extra members.
    fn genesis_with_members(admins: &[&SigningKey], extra_members: &[u8]) -> FenceRecord {
        let mut member_ids: Vec<String> = admins
            .iter()
            .map(|admin| encode_hex(&admin.verifying_key().to_bytes()))
            .collect();
        member_ids.extend(extra_members.iter().map(|seed| dev(*seed)));
        member_ids.sort();
        let admin_ids: Vec<String> = admins
            .iter()
            .map(|admin| encode_hex(&admin.verifying_key().to_bytes()))
            .collect();
        let mut fence = FenceRecord {
            v: 1,
            kind: FenceKind::Genesis,
            group_id: String::new(),
            generation: 0,
            prev_fence: None,
            reason: FenceReason::Genesis,
            as_of_ms: T0,
            genesis_nonce: Some(TEST_NONCE.to_owned()),
            snapshot: empty_snapshot("Local", &member_ids, &admin_ids, 1),
            ops: Vec::new(),
            signatures: Vec::new(),
            admin_acceptances: Vec::new(),
            member_acceptances: Vec::new(),
            anchor_sig: None,
            id: String::new(),
        };
        fence.group_id = fence.derive_group_id().expect("genesis group id");
        fence.id = fence.compute_id().expect("genesis id");
        let payload = fence.signing_payload().expect("genesis payload");
        for admin in admins {
            fence
                .signatures
                .push(SignatureEntry::sign(admin, DOMAIN_FENCE, &payload));
        }
        fence.signatures.sort_by(|l, r| l.signer.cmp(&r.signer));
        fence
    }

    fn genesis(admins: &[&SigningKey]) -> FenceRecord {
        genesis_with_members(admins, &[])
    }

    fn invite_op(
        admin: &SigningKey,
        group_id: &str,
        fence_id: &str,
        code_number: u32,
    ) -> OpRecord {
        let code = format!("{code_number:032x}");
        OpRecord::sign(
            admin,
            group_id,
            fence_id,
            &[],
            json!({
                "kind": "invite",
                "code_hash": invite_code_hash(&code),
                "expires_at_ms": T0 + 600_000,
                "target_device_id": null,
            }),
        )
        .expect("invite op")
    }

    fn add_op(
        admin: &SigningKey,
        joiner: &SigningKey,
        group_id: &str,
        fence_id: &str,
        invite: &OpRecord,
        code_number: u32,
    ) -> OpRecord {
        let code = format!("{code_number:032x}");
        let witness = sign_invite_witness(
            admin,
            group_id,
            fence_id,
            &invite.id,
            &invite_code_hash(&code),
            &encode_hex(&joiner.verifying_key().to_bytes()),
        )
        .expect("invite witness");
        OpRecord::sign(
            joiner,
            group_id,
            fence_id,
            std::slice::from_ref(&invite.id),
            json!({"kind": "member_add", "invite_id": invite.id, "witness": witness}),
        )
        .expect("member add op")
    }

    #[test]
    fn round_trip_preserves_records_pending_state_and_signature_copies() {
        let dir = TempDir::new("hostless-store-roundtrip");
        let store = HostlessStore::new(dir.as_ref());
        assert!(store.load().expect("fresh load").is_none());

        let (a, b, c, d) = (key(1), key(2), key(3), key(4));
        let base = genesis_with_members(&[&a, &b], &[3]);
        let mut initial = Ledger::new(base.clone()).expect("genesis");

        // Two copies of a 2-of-2 admin_add fence: partial (invalid) and fully signed.
        let snap = empty_snapshot(
            "Local",
            &[dev(1), dev(2), dev(3)],
            &[dev(1), dev(2), dev(3)],
            1,
        );
        let mut partial = FenceRecord {
            v: 1,
            kind: FenceKind::Fence,
            group_id: base.group_id.clone(),
            generation: 1,
            prev_fence: Some(base.id.clone()),
            reason: FenceReason::AdminAdd,
            as_of_ms: T0,
            genesis_nonce: None,
            snapshot: snap,
            ops: Vec::new(),
            signatures: Vec::new(),
            admin_acceptances: Vec::new(),
            member_acceptances: Vec::new(),
            anchor_sig: None,
            id: String::new(),
        };
        partial.id = partial.compute_id().expect("fence id");
        let payload = partial.signing_payload().expect("fence payload");
        partial.signatures = signed_entries(DOMAIN_FENCE, &a, &payload);
        let mut full = partial.clone();
        full.signatures = signed_entries(DOMAIN_FENCE, &a, &payload);
        full.signatures
            .push(SignatureEntry::sign(&b, DOMAIN_FENCE, &payload));
        full.signatures.sort_by(|l, r| l.signer.cmp(&r.signer));
        full.admin_acceptances = signed_entries(DOMAIN_ADMIN_ACCEPT, &c, &payload);
        initial
            .insert_fence(partial.clone())
            .expect("insert partial");
        initial.insert_fence(full.clone()).expect("insert full");
        assert_eq!(initial.resolve().expect("resolve").head.id, full.id);

        // A pending epoch_bump fence cites an invite + member.add not yet stored.
        let invite = invite_op(&a, &base.group_id, &full.id, 1);
        let add = add_op(&a, &d, &base.group_id, &full.id, &invite, 1);
        let bump_snap = empty_snapshot(
            "Local",
            &[dev(1), dev(2), dev(3), dev(4)],
            &[dev(1), dev(2), dev(3)],
            2,
        );
        let mut pending = FenceRecord {
            v: 1,
            kind: FenceKind::Fence,
            group_id: base.group_id.clone(),
            generation: 2,
            prev_fence: Some(full.id.clone()),
            reason: FenceReason::EpochBump,
            as_of_ms: T0 + 10,
            genesis_nonce: None,
            snapshot: bump_snap,
            ops: {
                let mut ops = vec![invite.id.clone(), add.id.clone()];
                ops.sort();
                ops
            },
            signatures: Vec::new(),
            admin_acceptances: Vec::new(),
            member_acceptances: Vec::new(),
            anchor_sig: None,
            id: String::new(),
        };
        let pending_id = pending.compute_id().expect("pending id");
        pending.id = pending_id.clone();
        let pending_payload = pending.signing_payload().expect("pending payload");
        pending.signatures = signed_entries(DOMAIN_FENCE, &a, &pending_payload);
        pending
            .signatures
            .push(SignatureEntry::sign(&b, DOMAIN_FENCE, &pending_payload));
        pending.signatures.sort_by(|l, r| l.signer.cmp(&r.signer));
        initial
            .insert_fence(pending.clone())
            .expect("insert pending");
        assert!(initial
            .resolve()
            .expect("resolve")
            .pending_fences
            .contains(&pending.id));

        store.save(&initial).expect("save");
        let loaded = store.load().expect("load").expect("some ledger");
        let resolved = loaded.resolve().expect("resolve loaded");
        assert_eq!(
            resolved.head.id, full.id,
            "pending fence must not become head"
        );
        assert!(resolved.pending_fences.contains(&pending.id));
        assert_eq!(resolved.snapshot.members.len(), 3);

        // After a restart the missing records arrive and the persisted pending fence applies.
        let mut loaded = loaded;
        loaded.insert_op(invite).expect("invite");
        loaded.insert_op(add).expect("member add");
        let resolved = loaded.resolve().expect("resolve after ops");
        assert_eq!(resolved.head.id, pending.id);
        assert!(resolved.snapshot.members.contains(&dev(4)));
        assert_eq!(resolved.snapshot.epoch, 2);

        // The reloaded store still holds both copies and commits byte-stably.
        store.save(&loaded).expect("save with ops");
        let first_save = fs::read(store.ledger_path()).expect("ledger bytes");
        store.save(&loaded).expect("save again");
        let second_save = fs::read(store.ledger_path()).expect("ledger bytes");
        assert_eq!(second_save.len(), first_save.len());
        assert!(
            second_save == first_save,
            "identical records must encode identically"
        );
        let reloaded = store.load().expect("reload").expect("ledger");
        assert_eq!(reloaded.resolve().expect("resolve").head.id, pending.id);
    }

    #[test]
    fn old_host_authority_files_are_ignored_and_untouched() {
        let dir = TempDir::new("hostless-store-old-files");
        let control = dir.as_ref().join("control");
        fs::create_dir_all(&control).expect("control dir");
        let old_group = control.join("group.json");
        fs::write(
            &old_group,
            br#"{"v":1,"group_name":"OldHost","members":["bogus"]}"#,
        )
        .expect("old group file");
        fs::write(dir.as_ref().join("role.json"), br#"{"role":"hub"}"#).expect("role file");

        let store = HostlessStore::new(dir.as_ref());
        assert!(
            store.load().expect("load").is_none(),
            "old host files are not hostless authority"
        );
        let ledger = Ledger::new(genesis(&[&key(1)])).expect("genesis");
        store.save(&ledger).expect("save");
        let loaded = store.load().expect("load").expect("ledger");
        assert_eq!(loaded.resolve().expect("resolve").snapshot.name, "Local");
        assert_eq!(
            fs::read(&old_group).expect("old group still there"),
            br#"{"v":1,"group_name":"OldHost","members":["bogus"]}"#
        );
        assert_eq!(
            store.namespace(),
            dir.as_ref().join("group-hostless").join("v1")
        );
    }

    #[test]
    fn corrupt_or_foreign_document_is_a_closed_error_not_a_reset() {
        let dir = TempDir::new("hostless-store-corrupt");
        let store = HostlessStore::new(dir.as_ref());
        fs::create_dir_all(store.namespace()).expect("namespace");
        fs::write(store.ledger_path(), b"{not json").expect("corrupt");
        assert!(matches!(store.load(), Err(StoreError::Corrupt(_))));

        fs::write(
            store.ledger_path(),
            br#"{"format":"summrise-hostless-group","version":2,"genesis":null,"fences":[],"ops":[]}"#,
        )
        .expect("foreign version");
        assert!(matches!(store.load(), Err(StoreError::Corrupt(_))));

        // A valid JSON document with an unknown field is refused rather than interpreted.
        fs::write(
            store.ledger_path(),
            br#"{"format":"summrise-hostless-group","version":1,"genesis":null,"fences":[],"ops":[],"anchor_seed":"AA"}"#,
        )
        .expect("extra field");
        assert!(matches!(store.load(), Err(StoreError::Corrupt(_))));
    }

    #[test]
    fn leftover_temporary_is_ignored_and_a_failed_write_never_becomes_a_ledger() {
        let dir = TempDir::new("hostless-store-atomic");
        let store = HostlessStore::new(dir.as_ref());
        let ledger = Ledger::new(genesis(&[&key(1)])).expect("genesis");
        store.save(&ledger).expect("save");
        let committed = fs::read(store.ledger_path()).expect("committed bytes");

        // A crash before rename leaves only a sibling temporary; the committed ledger wins.
        let leftover = store.namespace().join(".ledger.json.deadbeef.tmp");
        fs::write(&leftover, b"half-written").expect("leftover");
        let loaded = store.load().expect("load").expect("ledger");
        assert_eq!(
            loaded.resolve().expect("resolve").head.id,
            ledger.genesis_id()
        );
        assert_eq!(
            fs::read(store.ledger_path()).expect("committed bytes"),
            committed
        );
        fs::remove_file(&leftover).expect("cleanup");

        // A rename that cannot land (the destination is a directory) leaves no committed
        // ledger at the path and cleans up its temporary sibling.
        let blocker = TempDir::new("hostless-store-atomic-blocker");
        let blocked_store = HostlessStore::new(blocker.as_ref());
        fs::create_dir_all(blocked_store.ledger_path()).expect("blocker directory");
        assert!(matches!(
            blocked_store.save(&ledger),
            Err(StoreError::Io(_))
        ));
        assert!(blocked_store.ledger_path().is_dir());
        let leftovers: Vec<_> = fs::read_dir(blocked_store.namespace())
            .expect("read namespace")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "failed write must remove its temporary"
        );
    }

    #[test]
    fn stored_document_has_only_records_and_no_anchor_secret() {
        let dir = TempDir::new("hostless-store-no-secret");
        let store = HostlessStore::new(dir.as_ref());
        let anchor = key(0xa0);
        let anchor_secret = anchor.to_bytes();
        let ledger = Ledger::new(genesis(&[&key(1)])).expect("genesis");
        store.save(&ledger).expect("save");
        let bytes = fs::read(store.ledger_path()).expect("bytes");
        let text = String::from_utf8(bytes.clone()).expect("utf8");
        assert!(
            !text.contains(&encode_hex(&anchor_secret)),
            "the anchor private key must never be persisted"
        );
        assert!(
            !bytes
                .windows(anchor_secret.len())
                .any(|window| window == anchor_secret.as_slice()),
            "raw anchor secret bytes must never be persisted"
        );
        let document: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        let keys: Vec<&str> = document
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["fences", "format", "genesis", "ops", "version"]);
        assert!(!text.contains("anchor_seed"));
        assert!(!text.contains("private"));
    }
}
