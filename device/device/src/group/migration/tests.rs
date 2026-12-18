//! Slice 5 migration, anchor and legacy-boundary tests.
//!
//! Every fixture is synthetic and local: a 2.2.0 host data directory written in the exact
//! `control/{group,workspace,devices,tokens}.json` shape the 2.2.0 store reads, deterministic
//! test keys, and temporary member data directories. No live host, no canary file and no
//! network is touched.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signer as _, SigningKey};
use serde_json::{json, Value};

use crate::group::fence::{
    build_genesis as core_build_genesis, verify_domain, FenceKind, FenceReason, FenceRecord,
    GroupPolicy, HostlessStore, Ledger, OpRecord, SignatureEntry, Snapshot, StoreError,
    TokenRecord, DOMAIN_RECOVERY, MAX_TOKENS,
};
use crate::group::proto::codes;
use crate::group::store::{GroupDoc, GroupRole, GroupSeed, GroupStore};
use crate::test_support::TempDir;

use super::anchor;
use super::bundle::{
    self, export_bundle, snapshot_from_bundle, split_id_list, verify_bundle, Bundle, ExportOptions,
    EXCLUDED_DEVICE_KIND, EXCLUDED_EXPIRED, EXCLUDED_LEGACY_EPOCH_NONE, EXCLUDED_STALE_EPOCH,
};
use super::error::{MigrationError, Result};
use super::genesis::{self, GenesisFile, ImportOptions};
use super::hoststore;
use super::legacy::{
    self, inspect_legacy_facts, retire_legacy_authority, LEGACY_CONTROL_FACT_REFUSED,
    LEGACY_GRANT_REFUSED, LEGACY_GROUP_RPC_REFUSED, LEGACY_HOST_ADDRESS_REFUSED,
    LEGACY_HOST_AUTHORITY_REFUSED, LEGACY_PRINCIPAL_REFUSED, LEGACY_REMOTE_FRAME_REFUSED,
    LEGACY_REVOCATIONS_REFUSED, LEGACY_ROUTE_REFUSED, LEGACY_SUBKEY_REFUSED,
    LEGACY_TOKEN_SCOPE_REFUSED, OLD_GROUP_OPS,
};
use super::rollback;
use super::util::{self, key_id};

pub(super) const NOW: u64 = 1_800_000_000_000;
pub(super) const AS_OF: u64 = NOW + 5_000;
pub(super) const WORKSPACE: &str = "427b2801d9877324791cb743600910d0";

pub(super) fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

pub(super) fn id_of(key: &SigningKey) -> String {
    key_id(key)
}

pub(super) fn ids(keys: &[&SigningKey]) -> Vec<String> {
    keys.iter().map(|key| id_of(key)).collect()
}

pub(super) fn write_private(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("fixture directory");
    }
    fs::write(path, bytes).expect("fixture file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
    }
}

pub(super) fn write_seed(path: &Path, key: &SigningKey) {
    write_private(
        path,
        format!("{}\n", util::encode_hex(&key.to_bytes())).as_bytes(),
    );
}

pub(super) fn write_json(path: &Path, value: &Value) {
    write_private(
        path,
        format!("{}\n", serde_json::to_string_pretty(value).expect("json")).as_bytes(),
    );
}

pub(super) fn expect_err<T: std::fmt::Debug>(result: Result<T>, code: &str) -> MigrationError {
    match result {
        Ok(value) => panic!("expected refusal {code}, got Ok({value:?})"),
        Err(error) => {
            assert_eq!(error.code, code, "unexpected refusal: {error}");
            error
        }
    }
}

pub(super) fn read_ledger(data_dir: &Path) -> Ledger {
    HostlessStore::new(data_dir)
        .load()
        .expect("ledger readable")
        .expect("ledger present")
}

pub(super) fn token_id(name: &str) -> String {
    util::sha256_hex(format!("fixture-token-id:{name}").as_bytes())
}

pub(super) fn token_hash(name: &str) -> String {
    util::sha256_hex(format!("fixture-token-hash:{name}").as_bytes())
}

/// One synthetic 2.2.0 host store shaped like the canary: hub + 9VH + 84T members plus two
/// stale `DESKTOP-CPH4KB2` rows in `devices.json`, three admins after pre-promotion, a fleet
/// token with plugin tools, a future-expiring token, a legacy no-epoch fleet token, an expired
/// token and a `device`-kind token. Keys are deterministic test seeds, never canary keys.
pub(super) struct HostFixture {
    pub(super) dir: TempDir,
    pub(super) data: PathBuf,
    pub(super) now_ms: u64,
    pub(super) workspace: String,
    pub(super) hub: SigningKey,
    pub(super) nine: SigningKey,
    pub(super) eight: SigningKey,
    pub(super) cph: SigningKey,
    pub(super) cph2: SigningKey,
    pub(super) anchor: SigningKey,
}

impl HostFixture {
    pub(super) fn new(label: &str) -> Self {
        let dir = TempDir::new(label);
        let data = dir.join("data");
        let fixture = Self {
            dir,
            data,
            now_ms: NOW,
            workspace: WORKSPACE.to_owned(),
            hub: key(0x21),
            nine: key(0x22),
            eight: key(0x23),
            cph: key(0x24),
            cph2: key(0x25),
            anchor: key(0x31),
        };
        write_seed(&fixture.data.join("identity.key"), &fixture.hub);
        fixture.write_workspace(1);
        fixture.write_group(
            &[&fixture.hub, &fixture.nine, &fixture.eight],
            &[
                &fixture.hub,
                &fixture.nine,
                &fixture.eight,
                &fixture.cph,
                &fixture.cph2,
            ],
        );
        fixture.write_devices(&[
            (&fixture.hub, "DESKTOP-HUB"),
            (&fixture.nine, "DESKTOP-9VH"),
            (&fixture.eight, "DESKTOP-84T"),
            (&fixture.cph, "DESKTOP-CPH4KB2"),
            (&fixture.cph2, "DESKTOP-CPH4KB2"),
        ]);
        fixture.write_tokens(&fixture.default_tokens());
        write_private(
            &fixture.data.join("audit.db"),
            b"SQLite format 3\0fixture-audit-index",
        );
        // The canary hub runs as the old group-host role; retirement moves this file too.
        write_json(
            &fixture.data.join("role.json"),
            &json!({"role": "hub", "entry": "group_host", "epoch": 1}),
        );
        // A retained mesh transport pointer (not group authority; must survive retirement).
        work_console_pointer(&fixture.data);
        // Old host authority/custody files, as the canary hub has them.
        write_private(
            &fixture.data.join("control/subkey.seed"),
            b"00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff\n",
        );
        write_private(
            &fixture.data.join("secrets/epoch-1.seed"),
            b"00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff\n",
        );
        write_private(
            &fixture.data.join("secrets/root.pub"),
            format!("{}\n", "11".repeat(32)).as_bytes(),
        );
        write_private(
            &fixture.data.join("secrets/legacy-credential"),
            b"retired-legacy-credential-do-not-copy\n",
        );
        fixture
    }

    pub(super) fn hub_id(&self) -> String {
        id_of(&self.hub)
    }

    pub(super) fn nine_id(&self) -> String {
        id_of(&self.nine)
    }

    pub(super) fn eight_id(&self) -> String {
        id_of(&self.eight)
    }

    pub(super) fn cph_id(&self) -> String {
        id_of(&self.cph)
    }

    pub(super) fn cph2_id(&self) -> String {
        id_of(&self.cph2)
    }

    /// The fixture's default `devices.json` has five rows (hub, 9VH, 84T and two stale CPH).
    fn device_rows(&self) -> usize {
        5
    }

    pub(super) fn anchor_pub(&self) -> String {
        id_of(&self.anchor)
    }

    pub(super) fn write_workspace(&self, epoch: u64) {
        write_json(
            &self.data.join("control/workspace.json"),
            &json!({
                "id": self.workspace,
                "name": "Local",
                "grant_epoch": epoch,
                "hub": self.hub_id(),
            }),
        );
    }

    pub(super) fn write_group(&self, admins: &[&SigningKey], members: &[&SigningKey]) {
        let admin_ids: Vec<String> = ids(admins);
        let mut roles = BTreeMap::new();
        for member in members {
            let id = id_of(member);
            let role = if admin_ids.contains(&id) {
                GroupRole::Admin
            } else {
                GroupRole::Member
            };
            roles.insert(id, role);
        }
        let doc = GroupDoc {
            v: 1,
            name: "Local".to_owned(),
            created_at_ms: NOW - 10_000,
            updated_at_ms: NOW - 1_000,
            hub_peer_id: self.hub_id(),
            hub_device_id: self.hub_id(),
            roles,
            join_codes: Vec::new(),
            pairing_codes: Vec::new(),
            presence: BTreeMap::from([(
                self.hub_id(),
                crate::group::store::PresenceRow {
                    last_seen_ms: NOW - 1_000,
                },
            )]),
        };
        write_json(
            &self.data.join("control/group.json"),
            &serde_json::to_value(&doc).expect("doc json"),
        );
    }

    pub(super) fn write_devices(&self, rows: &[(&SigningKey, &str)]) {
        let values: Vec<Value> = rows
            .iter()
            .map(|(key, name)| {
                json!({
                    "id": id_of(key),
                    "public_key": id_of(key),
                    "name": name,
                    "owner": self.workspace,
                    "registered_at_ms": NOW - 50_000,
                    "last_seen_ms": NOW - 1_000,
                    "last_version": "2.0.50",
                    "token_hash": util::sha256_hex(format!("channel-token:{}", id_of(key)).as_bytes()),
                })
            })
            .collect();
        write_json(
            &self.data.join("control/devices.json"),
            &Value::Array(values),
        );
    }

    pub(super) fn fleet_row(
        &self,
        name: &str,
        scope: &[&SigningKey],
        tools: &[&str],
        allow_destructive: bool,
        grant_epoch: Option<u64>,
        expires_at_ms: Option<u64>,
    ) -> Value {
        json!({
            "id": token_id(name),
            "name": name,
            "kind": "fleet",
            "device_id": "",
            "device_ids": ids(scope),
            "tools": tools,
            "allow_destructive": allow_destructive,
            "created_at_ms": NOW - 20_000,
            "expires_at_ms": expires_at_ms,
            "hash": token_hash(name),
            "owner_hex": self.workspace,
            "grant_epoch": grant_epoch,
        })
    }

    pub(super) fn device_row(
        &self,
        name: &str,
        device: &SigningKey,
        tools: &[&str],
        allow_destructive: bool,
        grant_epoch: Option<u64>,
        expires_at_ms: Option<u64>,
    ) -> Value {
        json!({
            "id": token_id(name),
            "name": name,
            "kind": "device",
            "device_id": id_of(device),
            "tools": tools,
            "allow_destructive": allow_destructive,
            "created_at_ms": NOW - 20_000,
            "expires_at_ms": expires_at_ms,
            "hash": token_hash(name),
            "owner_hex": self.workspace,
            "grant_epoch": grant_epoch,
        })
    }

    pub(super) fn default_tokens(&self) -> Vec<Value> {
        vec![
            self.fleet_row(
                "work-dsh-mcp",
                &[&self.hub, &self.nine, &self.eight],
                &[
                    "plugin.work",
                    "files.read",
                    "runs.exec",
                    "state.get",
                    "host.facts",
                ],
                true,
                Some(1),
                None,
            ),
            self.fleet_row(
                "future-fleet",
                &[&self.hub, &self.eight],
                &["state.get"],
                false,
                Some(1),
                Some(NOW + 100_000),
            ),
            self.fleet_row(
                "legacy-fleet",
                &[&self.hub, &self.nine],
                &["state.get"],
                false,
                None,
                None,
            ),
            self.fleet_row(
                "expired-fleet",
                &[&self.nine],
                &["state.get"],
                false,
                Some(1),
                Some(NOW - 1_000),
            ),
            self.device_row(
                "local-84t",
                &self.eight,
                &["state.get"],
                false,
                Some(1),
                None,
            ),
        ]
    }

    pub(super) fn write_tokens(&self, rows: &[Value]) {
        write_json(
            &self.data.join("control/tokens.json"),
            &Value::Array(rows.to_vec()),
        );
    }

    pub(super) fn options(&self, allowlist: &[&SigningKey]) -> ExportOptions {
        ExportOptions {
            data_dir: self.data.clone(),
            allowlist: ids(allowlist),
            admins: None,
            anchor_pubkey: self.anchor_pub(),
            policy: GroupPolicy::default(),
            min_admins: 3,
            materialize_legacy_scope: false,
            issuer: None,
            now_ms: self.now_ms,
            host_key_file: None,
            audit_db: None,
            require_audit: false,
        }
    }

    pub(super) fn export_default(&self) -> Bundle {
        export_bundle(&self.options(&[&self.hub, &self.nine, &self.eight])).expect("export")
    }

    pub(super) fn build(&self, bundle: &Bundle) -> GenesisFile {
        let keys = vec![self.hub.clone(), self.nine.clone(), self.eight.clone()];
        genesis::build_genesis(
            bundle,
            &self.hub_id(),
            &keys,
            Some(&"ab".repeat(32)),
            Some(AS_OF),
            self.now_ms,
        )
        .expect("genesis")
    }
}

pub(super) fn member_data(
    dir: &TempDir,
    label: &str,
    key: &SigningKey,
    host_client: bool,
) -> PathBuf {
    let data = dir.join(label);
    fs::create_dir_all(&data).expect("member data");
    write_seed(&data.join("identity.key"), key);
    if host_client {
        write_json(
            &data.join("group-client.json"),
            &json!({
                "host_peer_id": "aa".repeat(32),
                "group_name": "Local",
                "role": "member",
                "local_admin": false,
            }),
        );
    }
    work_console_pointer(&data);
    data
}

/// A retained mesh transport pointer (not group authority; must survive retirement/import).
fn work_console_pointer(data: &Path) {
    write_json(
        &data.join("console.json"),
        &json!({"mesh": {"broker": "https://example.invalid:8443"}}),
    );
}

pub(super) fn import_options(data: &Path, retire: Option<PathBuf>) -> ImportOptions {
    ImportOptions {
        data_dir: data.to_path_buf(),
        identity_key_file: None,
        retire_legacy: retire,
        now_ms: NOW,
    }
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// Bundle export and mapping
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn export_builds_canary_shaped_bundle_and_verifies() {
    let fixture = HostFixture::new("export-shape");
    let bundle = fixture.export_default();
    let report = verify_bundle(&bundle, &fixture.hub_id()).expect("bundle verifies");

    assert_eq!(bundle.format, bundle::BUNDLE_FORMAT);
    assert_eq!(bundle.version, bundle::BUNDLE_VERSION);
    assert_eq!(bundle.signature.signer, fixture.hub_id());
    assert_eq!(bundle.body.source.group_name, "Local");
    assert_eq!(bundle.body.epoch, 1);
    assert_eq!(bundle.body.issuer, fixture.hub_id());
    assert_eq!(bundle.body.anchor_pubkey, fixture.anchor_pub());

    // Members are exactly the allowlist (hub + 9VH + 84T); both CPH rows are excluded.
    assert_eq!(
        report.members,
        vec![fixture.hub_id(), fixture.nine_id(), fixture.eight_id()]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    );
    assert!(!report.members.contains(&fixture.cph_id()));
    assert!(!report.members.contains(&fixture.cph2_id()));
    // Admins: hub + 9VH + 84T after pre-promotion.
    assert_eq!(report.admins.len(), 3);
    assert!(report.admins.contains(&fixture.hub_id()));
    assert!(report.admins.contains(&fixture.nine_id()));
    assert!(report.admins.contains(&fixture.eight_id()));

    // Token mapping: 3 migrated, 2 excluded, 5 pre-cutover.
    assert_eq!(report.migrated_tokens, 3);
    assert_eq!(report.excluded_tokens, 2);
    assert_eq!(report.pre_cutover_tokens, 5);
    assert_eq!(report.materialized_scopes, 0);

    let work = bundle
        .body
        .tokens
        .iter()
        .find(|token| token.name == "work-dsh-mcp")
        .expect("work-dsh-mcp migrated");
    assert_eq!(work.kind, "fleet");
    assert_eq!(work.id, token_id("work-dsh-mcp"));
    assert_eq!(work.token_hash, token_hash("work-dsh-mcp"));
    assert_eq!(work.grant_epoch, 1);
    assert_eq!(work.issuer, fixture.hub_id());
    assert!(work.allow_destructive);
    // Tools sorted and deduped; plugin tool names preserved (never filtered by a build registry).
    let mut expected_tools = vec![
        "files.read",
        "host.facts",
        "plugin.work",
        "runs.exec",
        "state.get",
    ];
    expected_tools.sort();
    assert_eq!(work.tools, expected_tools);
    assert!(work.tools.contains(&"plugin.work".to_owned()));
    // Explicit non-empty scope, sorted.
    let mut expected_scope = ids(&[&fixture.hub, &fixture.nine, &fixture.eight]);
    expected_scope.sort();
    assert_eq!(work.device_ids, expected_scope);

    let future = bundle
        .body
        .tokens
        .iter()
        .find(|token| token.name == "future-fleet")
        .expect("future-fleet migrated");
    assert_eq!(future.expires_at_ms, Some(NOW + 100_000));

    let legacy = bundle
        .body
        .tokens
        .iter()
        .find(|token| token.name == "legacy-fleet")
        .expect("legacy no-epoch token mapped at E=1");
    assert!(legacy.legacy_epoch_none);
    assert_eq!(legacy.grant_epoch, 1);

    let excluded: BTreeMap<&str, &str> = bundle
        .body
        .excluded_tokens
        .iter()
        .map(|token| (token.name.as_str(), token.reason.as_str()))
        .collect();
    assert_eq!(excluded.get("local-84t"), Some(&EXCLUDED_DEVICE_KIND));
    assert_eq!(excluded.get("expired-fleet"), Some(&EXCLUDED_EXPIRED));

    // Pre-cutover accounting covers every active row with the migrated flag.
    let pre: BTreeMap<&str, bool> = bundle
        .body
        .pre_cutover_tokens
        .iter()
        .map(|token| (token.name.as_str(), token.migrated))
        .collect();
    assert_eq!(pre.len(), 5);
    assert_eq!(pre.get("work-dsh-mcp"), Some(&true));
    assert_eq!(pre.get("future-fleet"), Some(&true));
    assert_eq!(pre.get("legacy-fleet"), Some(&true));
    assert_eq!(pre.get("expired-fleet"), Some(&false));
    assert_eq!(pre.get("local-84t"), Some(&false));

    // Snapshot is the exact state-core input: epoch E, no revocations, sorted tokens/ids.
    let snapshot = snapshot_from_bundle(&bundle.body).expect("snapshot");
    assert_eq!(snapshot.epoch, 1);
    assert_eq!(snapshot.name, "Local");
    assert_eq!(snapshot.anchor_pubkey, fixture.anchor_pub());
    assert_eq!(snapshot.members, report.members);
    assert_eq!(snapshot.admins, report.admins);
    assert!(snapshot.revocations.is_empty());
    assert_eq!(snapshot.tokens.len(), 3);
    assert!(snapshot
        .tokens
        .windows(2)
        .all(|pair| pair[0].id < pair[1].id));

    // No plaintext bearer, no last-used metadata, no raw secret in the bundle JSON.
    let json = serde_json::to_string(&bundle).expect("bundle json");
    assert!(!json.contains("srm_"));
    assert!(!json.contains("last_used"));
    assert!(!json.contains("fixture-token-hash:"));
    assert!(!json.contains("token_hash\":\"fixture"));
}

#[test]
fn export_is_deterministic_and_records_source_digests() {
    let fixture = HostFixture::new("export-deterministic");
    let first = fixture.export_default();
    let second = fixture.export_default();
    assert_eq!(
        first, second,
        "same inputs and clock produce the identical bundle"
    );
    assert_eq!(
        bundle::canonical_body_bytes(&first.body).expect("canonical"),
        bundle::canonical_body_bytes(&second.body).expect("canonical")
    );

    // Provenance digests are the exact raw 2.2.0 files.
    let raw = |relative: &str| fs::read(fixture.data.join(relative)).expect("raw file");
    assert_eq!(
        first.body.source.group_json_sha256,
        util::sha256_hex(&raw("control/group.json"))
    );
    assert_eq!(
        first.body.source.workspace_json_sha256,
        util::sha256_hex(&raw("control/workspace.json"))
    );
    assert_eq!(
        first.body.source.devices_json_sha256,
        util::sha256_hex(&raw("control/devices.json"))
    );
    assert_eq!(
        first.body.source.tokens_json_sha256,
        util::sha256_hex(&raw("control/tokens.json"))
    );
    let audit = first
        .body
        .source
        .audit_db
        .clone()
        .expect("audit digest recorded");
    assert_eq!(audit.sha256, util::sha256_hex(&raw("audit.db")));
    assert_eq!(audit.bytes, raw("audit.db").len() as u64);

    // A different export instant changes the bundle hash (expiry accounting is time-bound).
    let mut options = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]);
    options.now_ms = NOW + 1;
    let later = export_bundle(&options).expect("second export");
    assert_ne!(first.bundle_hash, later.bundle_hash);

    // A missing audit index is allowed without --require-audit and refused with it.
    fs::remove_file(fixture.data.join("audit.db")).expect("remove audit");
    let no_audit = fixture.export_default();
    assert!(no_audit.body.source.audit_db.is_none());
    let mut strict = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]);
    strict.require_audit = true;
    expect_err(export_bundle(&strict), "audit_missing");
}

#[test]
fn export_excludes_cph_rows_by_allowlist_and_refuses_bad_allowlists() {
    let fixture = HostFixture::new("export-allowlist");
    // The default fixture carries 5 device rows including the two stale CPH rows; only the
    // allowlist becomes members.
    assert_eq!(fixture.device_rows(), 5);
    let bundle = fixture.export_default();
    let member_ids: Vec<&str> = bundle.body.members.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(member_ids.len(), 3);
    assert!(!member_ids.contains(&fixture.cph_id().as_str()));
    // CPH rows remain only in the old control store, untouched.
    assert!(fixture.data.join("control/devices.json").is_file());

    // Explicitly naming a CPH row as a member is the operator's decision; then it participates.
    let with_cph = export_bundle(&fixture.options(&[
        &fixture.hub,
        &fixture.nine,
        &fixture.eight,
        &fixture.cph,
    ]))
    .expect("explicit allowlist including CPH");
    assert_eq!(with_cph.body.members.len(), 4);

    // Empty allowlist and unknown allowlist ids are refused.
    let mut empty = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]);
    empty.allowlist = Vec::new();
    expect_err(export_bundle(&empty), "members_empty");

    let mut unknown = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]);
    unknown.allowlist.push("ee".repeat(32));
    expect_err(export_bundle(&unknown), "allowlist_unknown_device");

    let mut duplicate = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]);
    duplicate.allowlist.push(fixture.hub_id());
    expect_err(export_bundle(&duplicate), "duplicate_member");

    // The canary allowlist is exactly hub + 9VH + 84T.
    let canary = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]);
    assert_eq!(canary.allowlist.len(), 3);
    assert!(canary.allowlist.contains(&fixture.hub_id()));
}

#[test]
fn export_refuses_missing_or_unsafe_anchor() {
    let fixture = HostFixture::new("export-anchor");
    let mut options = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]);

    options.anchor_pubkey = String::new();
    expect_err(export_bundle(&options), "invalid_anchor_key");

    options.anchor_pubkey = "zz".repeat(32);
    expect_err(export_bundle(&options), "invalid_anchor_key");

    // A key-length hex that is not a valid Ed25519 point.
    options.anchor_pubkey = "00".repeat(32);
    expect_err(export_bundle(&options), "invalid_anchor_key");

    // The anchor must be separate from every member/host runtime key (offline custody).
    options.anchor_pubkey = fixture.hub_id();
    expect_err(export_bundle(&options), "anchor_is_member");

    options.anchor_pubkey = fixture.nine_id();
    expect_err(export_bundle(&options), "anchor_is_member");

    // The valid anchor from the fixture succeeds.
    options.anchor_pubkey = fixture.anchor_pub();
    export_bundle(&options).expect("valid anchor");
}

#[test]
fn export_refuses_zero_scope_and_non_member_scope_unless_materialized() {
    let fixture = HostFixture::new("export-scope");
    let cph_id = fixture.cph_id();

    // Zero-scope fleet token = the legacy all-machines wildcard shape: refused.
    let mut rows = fixture.default_tokens();
    let mut zero = fixture.fleet_row("zero-scope", &[], &["state.get"], false, Some(1), None);
    zero["id"] = json!(token_id("zero-scope"));
    zero["hash"] = json!(token_hash("zero-scope"));
    rows.push(zero.clone());
    fixture.write_tokens(&rows);
    let error = expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "token_scope_empty",
    );
    assert!(error.detail.contains("explicit non-empty"));
    rows.pop();

    // A token scoped to a non-member (a stale CPH row) is refused for operator decision.
    let mut stale_scope = fixture.fleet_row(
        "cph-scoped",
        &[&fixture.nine],
        &["state.get"],
        false,
        Some(1),
        None,
    );
    stale_scope["device_ids"] = json!([fixture.nine_id(), cph_id]);
    rows.push(stale_scope);
    fixture.write_tokens(&rows);
    let error = expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "token_scope_non_member",
    );
    assert!(error.detail.contains(&cph_id));

    // With the explicit operator choice, the scope is narrowed to the allowlist and recorded.
    let mut materialize = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]);
    materialize.materialize_legacy_scope = true;
    let bundle = export_bundle(&materialize).expect("materialized scope");
    let token = bundle
        .body
        .tokens
        .iter()
        .find(|token| token.name == "cph-scoped")
        .expect("cph-scoped migrated");
    assert_eq!(token.device_ids, vec![fixture.nine_id()]);
    let record = bundle
        .body
        .materialized_legacy_scopes
        .iter()
        .find(|scope| scope.token_id == token.id)
        .expect("materialized scope recorded");
    assert_eq!(record.old_scope, {
        let mut sorted = vec![fixture.nine_id(), cph_id.clone()];
        sorted.sort();
        sorted
    });
    assert_eq!(record.new_scope, vec![fixture.nine_id()]);
    verify_bundle(&bundle, &fixture.hub_id()).expect("materialized bundle verifies");

    // A token scoped only to non-members cannot be materialized to a non-empty scope.
    let mut cph_only = fixture.fleet_row(
        "cph-only",
        &[&fixture.cph],
        &["state.get"],
        false,
        Some(1),
        None,
    );
    cph_only["device_ids"] = json!([cph_id]);
    rows.pop();
    rows.push(cph_only);
    fixture.write_tokens(&rows);
    let mut materialize = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]);
    materialize.materialize_legacy_scope = true;
    expect_err(
        export_bundle(&materialize),
        "token_scope_empty_after_materialize",
    );
}

#[test]
fn export_refuses_bad_token_rows() {
    let fixture = HostFixture::new("export-bad-tokens");
    let base = fixture.default_tokens();

    // Duplicate id.
    let mut rows = base.clone();
    let mut duplicate = rows[0].clone();
    duplicate["hash"] = json!(token_hash("duplicate-id"));
    rows.push(duplicate);
    fixture.write_tokens(&rows);
    expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "duplicate_token_id",
    );

    // Duplicate hash.
    let mut rows = base.clone();
    let mut duplicate = rows[0].clone();
    duplicate["id"] = json!(token_id("duplicate-hash"));
    rows.push(duplicate);
    fixture.write_tokens(&rows);
    expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "duplicate_token_hash",
    );

    // Invalid name (control character).
    let mut rows = base.clone();
    rows[0]["name"] = json!("bad\nname");
    fixture.write_tokens(&rows);
    expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "invalid_token_name",
    );

    // Empty tools.
    let mut rows = base.clone();
    rows[0]["tools"] = json!([]);
    fixture.write_tokens(&rows);
    expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "token_tools_empty",
    );

    // Wildcard tool name.
    let mut rows = base.clone();
    rows[0]["tools"] = json!(["files.*"]);
    fixture.write_tokens(&rows);
    expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "token_tools_invalid",
    );

    // Kind disagreeing with scope shape.
    let mut rows = base.clone();
    rows[0]["kind"] = json!("device");
    fixture.write_tokens(&rows);
    expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "token_kind_mismatch",
    );

    // Duplicate device in scope.
    let mut rows = base.clone();
    rows[0]["device_ids"] = json!([fixture.nine_id(), fixture.nine_id()]);
    fixture.write_tokens(&rows);
    expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "token_scope_duplicate",
    );

    // A token minted under a future epoch is inconsistent with the workspace epoch.
    let mut rows = base.clone();
    rows[0]["grant_epoch"] = json!(2);
    fixture.write_tokens(&rows);
    expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "token_epoch_ahead",
    );

    // Zero expiry is malformed.
    let mut rows = base.clone();
    rows[0]["expires_at_ms"] = json!(0);
    fixture.write_tokens(&rows);
    expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "invalid_token_expiry",
    );

    // Restore and confirm the valid fixture still exports.
    fixture.write_tokens(&base);
    fixture.export_default();
}

#[test]
fn export_refuses_admin_policy_violations_and_supports_explicit_admins() {
    let fixture = HostFixture::new("export-admins");
    let allowlist = [&fixture.hub, &fixture.nine, &fixture.eight];

    // Old group with only the hub as admin: below the default min of 3.
    fixture.write_group(
        &[&fixture.hub],
        &[&fixture.hub, &fixture.nine, &fixture.eight],
    );
    let error = expect_err(
        export_bundle(&fixture.options(&allowlist)),
        "too_few_admins",
    );
    assert!(error.detail.contains("promote admins"));

    // The pilot/test escape hatch: an explicit lower minimum is honoured.
    let mut low = fixture.options(&allowlist);
    low.min_admins = 1;
    let single = export_bundle(&low).expect("one-admin test group");
    assert_eq!(single.body.admins.len(), 1);
    assert_eq!(single.body.admins[0], fixture.hub_id());

    // Explicit admins can promote members without touching group.json.
    let mut explicit = fixture.options(&allowlist);
    explicit.admins = Some(ids(&[&fixture.hub, &fixture.nine, &fixture.eight]));
    let promoted = export_bundle(&explicit).expect("explicit admins");
    assert_eq!(promoted.body.admins.len(), 3);

    // An old group.json admin outside the allowlist is refused unless an explicit admin set is given.
    fixture.write_group(
        &[&fixture.hub, &fixture.cph],
        &[&fixture.hub, &fixture.nine, &fixture.eight, &fixture.cph],
    );
    expect_err(
        export_bundle(&fixture.options(&allowlist)),
        "admin_not_member",
    );
    let mut explicit = fixture.options(&allowlist);
    explicit.admins = Some(ids(&[&fixture.hub, &fixture.nine, &fixture.eight]));
    export_bundle(&explicit).expect("explicit admin set overrides the old admin row");

    // Explicit admins must be members and unique.
    let mut bad = fixture.options(&allowlist);
    bad.admins = Some(ids(&[&fixture.hub, &fixture.nine, &fixture.cph]));
    expect_err(export_bundle(&bad), "admin_not_member");
    let mut duplicate = fixture.options(&allowlist);
    duplicate.admins = Some(vec![fixture.hub_id(), fixture.hub_id(), fixture.nine_id()]);
    expect_err(export_bundle(&duplicate), "duplicate_admin");

    // Empty admin set and policy errors are named refusals.
    let mut empty = fixture.options(&allowlist);
    empty.admins = Some(Vec::new());
    expect_err(export_bundle(&empty), "admins_empty");
    let mut bad_policy = fixture.options(&allowlist);
    bad_policy.policy.invite_ttl_ms = 1;
    expect_err(export_bundle(&bad_policy), "invalid_policy");
}

#[test]
fn epoch_two_mapping_excludes_stale_legacy_none_and_device_rows() {
    let fixture = HostFixture::new("export-epoch-two");
    fixture.write_workspace(2);
    let future = NOW + 100_000;
    let rows = vec![
        fixture.fleet_row(
            "epoch2-fleet",
            &[&fixture.hub, &fixture.eight],
            &["state.get"],
            false,
            Some(2),
            None,
        ),
        fixture.fleet_row(
            "epoch1-stale",
            &[&fixture.nine],
            &["state.get"],
            false,
            Some(1),
            None,
        ),
        fixture.fleet_row(
            "epoch-none",
            &[&fixture.nine],
            &["state.get"],
            false,
            None,
            None,
        ),
        fixture.fleet_row(
            "epoch2-future",
            &[&fixture.hub],
            &["state.get"],
            false,
            Some(2),
            Some(future),
        ),
        fixture.device_row(
            "epoch2-device",
            &fixture.eight,
            &["state.get"],
            false,
            Some(2),
            None,
        ),
    ];
    fixture.write_tokens(&rows);
    let bundle = export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]))
        .expect("epoch 2 export");
    assert_eq!(bundle.body.epoch, 2);
    assert_eq!(bundle.body.source.workspace_epoch, 2);

    let mut migrated: Vec<&str> = bundle
        .body
        .tokens
        .iter()
        .map(|token| token.name.as_str())
        .collect();
    migrated.sort_unstable();
    assert_eq!(migrated, vec!["epoch2-fleet", "epoch2-future"]);
    assert!(bundle
        .body
        .tokens
        .iter()
        .all(|token| token.grant_epoch == 2 && !token.legacy_epoch_none));

    let excluded: BTreeMap<&str, &str> = bundle
        .body
        .excluded_tokens
        .iter()
        .map(|token| (token.name.as_str(), token.reason.as_str()))
        .collect();
    assert_eq!(excluded.get("epoch1-stale"), Some(&EXCLUDED_STALE_EPOCH));
    assert_eq!(
        excluded.get("epoch-none"),
        Some(&EXCLUDED_LEGACY_EPOCH_NONE)
    );
    assert_eq!(excluded.get("epoch2-device"), Some(&EXCLUDED_DEVICE_KIND));
    // The future-expiring epoch-2 token is kept with its expiry.
    let kept = bundle
        .body
        .tokens
        .iter()
        .find(|token| token.name == "epoch2-future")
        .expect("kept");
    assert_eq!(kept.expires_at_ms, Some(future));

    let snapshot = snapshot_from_bundle(&bundle.body).expect("snapshot");
    assert_eq!(snapshot.epoch, 2);
    assert!(snapshot.tokens.iter().all(|token| token.epoch == 2));
    verify_bundle(&bundle, &fixture.hub_id()).expect("epoch 2 bundle verifies");
}

#[test]
fn export_refuses_missing_or_mismatched_host_store() {
    // Missing control/group.json.
    let dir = TempDir::new("export-missing-group");
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("data");
    let dummy = HostFixture::new("export-dummy");
    let mut options = dummy.options(&[&dummy.hub, &dummy.nine, &dummy.eight]);
    options.data_dir = data.clone();
    expect_err(export_bundle(&options), "host_store_missing");

    // Wrong identity key (not the old host's hub id).
    let fixture = HostFixture::new("export-wrong-identity");
    let other = key(0x77);
    let wrong_key = fixture.dir.join("wrong-identity.key");
    write_seed(&wrong_key, &other);
    let mut options = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]);
    options.host_key_file = Some(wrong_key);
    expect_err(export_bundle(&options), "host_identity_mismatch");

    // Missing identity key.
    fs::remove_file(fixture.data.join("identity.key")).expect("remove identity");
    expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "key_unreadable",
    );

    // Workspace host mismatch.
    let fixture = HostFixture::new("export-ws-mismatch");
    let mut workspace: Value = serde_json::from_slice(
        &fs::read(fixture.data.join("control/workspace.json")).expect("read"),
    )
    .expect("json");
    workspace["hub"] = json!("ee".repeat(32));
    write_json(&fixture.data.join("control/workspace.json"), &workspace);
    expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "workspace_host_mismatch",
    );

    // Corrupt group.json fails 2.2.0 validation.
    let fixture = HostFixture::new("export-corrupt-group");
    let mut doc: Value =
        serde_json::from_slice(&fs::read(fixture.data.join("control/group.json")).expect("read"))
            .expect("json");
    doc["name"] = json!("  Local  ");
    write_json(&fixture.data.join("control/group.json"), &doc);
    expect_err(
        export_bundle(&fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight])),
        "group_store_invalid",
    );

    // The old store is read-only across a failed export: tokens/group bytes unchanged.
    let fixture = HostFixture::new("export-readonly");
    let before = fs::read(fixture.data.join("control/group.json")).expect("read");
    let tokens_before = fs::read(fixture.data.join("control/tokens.json")).expect("read");
    fixture.export_default();
    assert_eq!(
        fs::read(fixture.data.join("control/group.json")).expect("read"),
        before
    );
    assert_eq!(
        fs::read(fixture.data.join("control/tokens.json")).expect("read"),
        tokens_before
    );
}

#[test]
fn split_id_list_trims_commas() {
    assert_eq!(
        split_id_list(&format!(" {}, {} ", "aa".repeat(32), "bb".repeat(32))),
        vec!["aa".repeat(32), "bb".repeat(32)]
    );
    assert!(split_id_list("  ,  ").is_empty());
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// Genesis, co-signing and import
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn genesis_prepare_sign_build_and_import_roundtrip() {
    let fixture = HostFixture::new("genesis-roundtrip");
    let bundle = fixture.export_default();
    let nonce = "ab".repeat(32);

    // Prepare: unsigned, nonce-derived group id, reported admins, incomplete.
    let unsigned =
        genesis::prepare_genesis(&bundle, &fixture.hub_id(), Some(&nonce), Some(AS_OF), NOW)
            .expect("prepare");
    assert_eq!(
        unsigned.fence.genesis_nonce.as_deref(),
        Some(nonce.as_str())
    );
    assert_eq!(unsigned.group_id, unsigned.fence.group_id);
    assert_eq!(
        unsigned.group_id,
        unsigned.fence.derive_group_id().expect("core derivation")
    );
    assert_ne!(unsigned.group_id, bundle.bundle_hash);
    assert_eq!(unsigned.fence.kind, FenceKind::Genesis);
    assert_eq!(unsigned.fence.reason, FenceReason::Genesis);
    assert_eq!(unsigned.fence.owner_snapshot(), &unsigned.fence.snapshot);
    assert_eq!(unsigned.fence.snapshot.epoch, 1);
    assert_eq!(unsigned.fence.snapshot.tokens.len(), 3);
    assert!(unsigned.fence.signatures.is_empty());
    let incomplete = genesis::verify_genesis(&unsigned, &fixture.hub_id(), false)
        .expect("unsigned verifies as incomplete");
    assert!(!incomplete.complete);
    expect_err(
        genesis::verify_genesis(&unsigned, &fixture.hub_id(), true),
        "incomplete_genesis",
    );

    // A default random nonce produces a distinct group id.
    let random = genesis::prepare_genesis(&bundle, &fixture.hub_id(), None, Some(AS_OF), NOW)
        .expect("random nonce");
    assert_ne!(random.genesis_nonce, unsigned.genesis_nonce);
    assert_ne!(random.group_id, unsigned.group_id);

    // Build uses the state core's build_genesis and asserts equality with the prepared fence.
    let built = genesis::build_genesis(
        &bundle,
        &fixture.hub_id(),
        &[
            fixture.hub.clone(),
            fixture.nine.clone(),
            fixture.eight.clone(),
        ],
        Some(&nonce),
        Some(AS_OF),
        NOW,
    )
    .expect("build");
    assert_eq!(built.fence.id, unsigned.fence.id);
    assert_eq!(built.group_id, unsigned.group_id);
    assert_eq!(built.fence.genesis_nonce, unsigned.fence.genesis_nonce);
    let report = genesis::verify_genesis(&built, &fixture.hub_id(), true)
        .expect("complete genesis verifies");
    assert!(report.complete);
    assert_eq!(report.signers, report.admins);
    assert_eq!(report.admins.len(), 3);
    assert_eq!(report.tokens, 3);
    assert_eq!(report.epoch, 1);
    assert_eq!(report.bundle_hash, bundle.bundle_hash);
    assert_eq!(report.genesis_nonce, nonce);

    // Missing admin keys are refused by build (all genesis admins sign).
    expect_err(
        genesis::build_genesis(
            &bundle,
            &fixture.hub_id(),
            &[fixture.hub.clone(), fixture.nine.clone()],
            Some(&nonce),
            Some(AS_OF),
            NOW,
        ),
        "incomplete_genesis",
    );
    // Non-admin keys are refused by build.
    expect_err(
        genesis::build_genesis(
            &bundle,
            &fixture.hub_id(),
            &[
                fixture.hub.clone(),
                fixture.nine.clone(),
                fixture.eight.clone(),
                key(0x77),
            ],
            Some(&nonce),
            Some(AS_OF),
            NOW,
        ),
        "signer_not_admin",
    );

    // Import on the old hub data dir first refuses while 2.2.0 authority is live...
    let error = expect_err(
        genesis::import_genesis(
            &built,
            &fixture.hub_id(),
            &import_options(&fixture.data, None),
        ),
        "legacy_authority_present",
    );
    assert!(error.detail.contains("control/group.json"));
    assert!(!genesis::has_hostless_ledger(&fixture.data));

    // ...then retires the old authority into the offline backup and writes the ledger.
    let backup = fixture.dir.join("offline-backup");
    let imported = genesis::import_genesis(
        &built,
        &fixture.hub_id(),
        &import_options(&fixture.data, Some(backup.clone())),
    )
    .expect("import on hub");
    assert_eq!(imported.status, "imported");
    assert_eq!(imported.device_id, fixture.hub_id());
    assert_eq!(imported.group_id, report.group_id);
    assert_eq!(imported.genesis_id, report.genesis_id);
    assert_eq!(imported.members.len(), 3);
    assert_eq!(imported.tokens, 3);
    let retired = imported.retired.expect("retired report");
    assert!(retired
        .moved
        .iter()
        .any(|item| item.relative_path == "control"));
    assert!(retired
        .moved
        .iter()
        .any(|item| item.relative_path == "secrets"));
    assert!(retired.manifest_path.is_some());
    // identity, audit and the mesh transport pointer stay; old authority moved.
    assert!(fixture.data.join("identity.key").is_file());
    assert!(fixture.data.join("audit.db").is_file());
    assert!(fixture.data.join("console.json").is_file());
    assert!(!fixture.data.join("control").exists());
    assert!(!fixture.data.join("secrets").exists());
    assert!(backup.join("Control").exists() || backup.join("control").exists());
    assert!(backup.join("retirement-manifest.json").is_file());

    // The ledger is the genesis-only slice-1 document at the shared store path.
    let ledger_path = HostlessStore::new(&fixture.data).ledger_path();
    assert_eq!(
        ledger_path,
        fixture
            .data
            .join("group-hostless")
            .join("v1")
            .join("ledger.json")
    );
    let document: Value =
        serde_json::from_slice(&fs::read(&ledger_path).expect("ledger")).expect("json");
    assert_eq!(document["format"], "summrise-hostless-group");
    assert_eq!(document["version"], 1);
    assert_eq!(document["fences"], json!([]));
    assert_eq!(document["ops"], json!([]));
    assert_eq!(document["genesis"]["id"], json!(report.genesis_id));
    assert_eq!(document["genesis"]["genesis_nonce"], json!(nonce));
    // No old host address/authority leaked into the hostless document.
    let text = fs::read_to_string(&ledger_path).expect("ledger text");
    assert!(!text.contains("host_peer_id"));
    assert!(!text.contains("hub_peer_id"));

    let ledger = read_ledger(&fixture.data);
    assert_eq!(ledger.genesis_id(), report.genesis_id);
    assert_eq!(ledger.group_id(), report.group_id);
    let resolved = ledger.resolve().expect("resolve");
    assert_eq!(resolved.chain, vec![report.genesis_id.clone()]);
    assert_eq!(resolved.snapshot, built.fence.snapshot);
    let live = ledger.live(NOW).expect("live");
    assert_eq!(live.snapshot, built.fence.snapshot);
    assert!(live.applied_ops.is_empty());

    // Re-import is idempotent and leaves the ledger bytes identical.
    let before = fs::read(&ledger_path).expect("ledger");
    let again = genesis::import_genesis(
        &built,
        &fixture.hub_id(),
        &import_options(&fixture.data, None),
    )
    .expect("idempotent");
    assert_eq!(again.status, "already_imported");
    assert_eq!(fs::read(&ledger_path).expect("ledger"), before);

    // Member imports: 9VH with a host-mode group-client retired; 84T clean.
    let members = TempDir::new("genesis-members");
    let nine_data = member_data(&members, "9vh", &fixture.nine, true);
    let eight_data = member_data(&members, "84t", &fixture.eight, false);
    let backup_nine = members.join("9vh-backup");
    let nine_report = genesis::import_genesis(
        &built,
        &fixture.hub_id(),
        &import_options(&nine_data, Some(backup_nine.clone())),
    )
    .expect("9vh import");
    assert_eq!(nine_report.status, "imported");
    assert_eq!(nine_report.device_id, fixture.nine_id());
    assert!(backup_nine.join("group-client.json").is_file());
    assert!(nine_data.join("identity.key").is_file());
    let eight_report = genesis::import_genesis(
        &built,
        &fixture.hub_id(),
        &import_options(&eight_data, None),
    )
    .expect("84t import");
    assert_eq!(eight_report.device_id, fixture.eight_id());
    assert_eq!(read_ledger(&nine_data).genesis_id(), report.genesis_id);
    assert_eq!(read_ledger(&eight_data).genesis_id(), report.genesis_id);

    // Non-member import refused; missing identity refused.
    let stray_data = member_data(&members, "stray", &key(0x77), false);
    expect_err(
        genesis::import_genesis(
            &built,
            &fixture.hub_id(),
            &import_options(&stray_data, None),
        ),
        "import_device_not_member",
    );
    let no_identity = members.join("no-identity");
    fs::create_dir_all(&no_identity).expect("dir");
    expect_err(
        genesis::import_genesis(
            &built,
            &fixture.hub_id(),
            &import_options(&no_identity, None),
        ),
        "identity_missing",
    );

    // A second, different genesis must not overwrite an existing hostless ledger.
    let other_nonce = "cd".repeat(32);
    let other = genesis::build_genesis(
        &bundle,
        &fixture.hub_id(),
        &[
            fixture.hub.clone(),
            fixture.nine.clone(),
            fixture.eight.clone(),
        ],
        Some(&other_nonce),
        Some(AS_OF),
        NOW,
    )
    .expect("other genesis");
    expect_err(
        genesis::import_genesis(
            &other,
            &fixture.hub_id(),
            &import_options(&fixture.data, None),
        ),
        "hostless_state_exists",
    );
    assert_eq!(fs::read(&ledger_path).expect("ledger"), before);
}

trait FenceExt {
    fn owner_snapshot(&self) -> &Snapshot;
}

impl FenceExt for FenceRecord {
    fn owner_snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
}

#[test]
fn genesis_multi_admin_sign_assembly_and_refusals() {
    let fixture = HostFixture::new("genesis-assembly");
    let bundle = fixture.export_default();
    let nonce = "ef".repeat(32);
    let unsigned =
        genesis::prepare_genesis(&bundle, &fixture.hub_id(), Some(&nonce), Some(AS_OF), NOW)
            .expect("prepare");

    // Each admin signs their own copy locally (no private keys leave the machine).
    let hub_partial = genesis::sign_genesis(
        std::slice::from_ref(&unsigned),
        &fixture.hub_id(),
        std::slice::from_ref(&fixture.hub),
        false,
    )
    .expect("hub sign");
    assert!(
        !genesis::verify_genesis(&hub_partial, &fixture.hub_id(), false)
            .expect("partial verify")
            .complete
    );
    let nine_partial = genesis::sign_genesis(
        std::slice::from_ref(&unsigned),
        &fixture.hub_id(),
        std::slice::from_ref(&fixture.nine),
        false,
    )
    .expect("nine sign");
    let eight_partial = genesis::sign_genesis(
        std::slice::from_ref(&unsigned),
        &fixture.hub_id(),
        std::slice::from_ref(&fixture.eight),
        false,
    )
    .expect("eight sign");

    // Three partials merge into a complete, core-validated genesis.
    let merged = genesis::sign_genesis(
        &[
            unsigned.clone(),
            hub_partial.clone(),
            nine_partial.clone(),
            eight_partial.clone(),
        ],
        &fixture.hub_id(),
        &[],
        true,
    )
    .expect("merge");
    let report =
        genesis::verify_genesis(&merged, &fixture.hub_id(), true).expect("merged verifies");
    assert!(report.complete);
    assert_eq!(report.signers, report.admins);

    // Merging the same partial twice is idempotent.
    let idempotent = genesis::sign_genesis(
        &[merged.clone(), hub_partial.clone()],
        &fixture.hub_id(),
        &[],
        true,
    )
    .expect("idempotent merge");
    assert_eq!(idempotent.fence.id, merged.fence.id);
    assert_eq!(idempotent.fence.signatures.len(), 3);

    // Requiring completeness on an incomplete set is a named refusal.
    expect_err(
        genesis::sign_genesis(
            std::slice::from_ref(&hub_partial),
            &fixture.hub_id(),
            &[],
            true,
        ),
        "incomplete_genesis",
    );

    // A key that is not an admin is refused.
    expect_err(
        genesis::sign_genesis(
            std::slice::from_ref(&unsigned),
            &fixture.hub_id(),
            &[key(0x77)],
            false,
        ),
        "signer_not_admin",
    );

    // A tampered signature on an input file is refused before any merge.
    let mut tampered = hub_partial.clone();
    tampered.fence.signatures[0].sig = "11".repeat(64);
    expect_err(
        genesis::verify_genesis(&tampered, &fixture.hub_id(), false),
        "bad_signature",
    );
    expect_err(
        genesis::sign_genesis(&[unsigned.clone(), tampered], &fixture.hub_id(), &[], false),
        "bad_signature",
    );

    // Inputs from different nonces cannot be merged.
    let other = genesis::prepare_genesis(
        &bundle,
        &fixture.hub_id(),
        Some(&"12".repeat(32)),
        Some(AS_OF),
        NOW,
    )
    .expect("other prepare");
    expect_err(
        genesis::sign_genesis(&[unsigned.clone(), other], &fixture.hub_id(), &[], false),
        "genesis_mismatch",
    );
}

#[test]
fn genesis_refuses_mismatched_snapshot_and_signatures() {
    let fixture = HostFixture::new("genesis-tamper");
    let bundle = fixture.export_default();
    let genesis = fixture.build(&bundle);

    // Tampering the genesis snapshot without re-signing is caught. The group id is derived from
    // the genesis body, so recompute it and the record id to reach the bundle/snapshot check.
    let mut tampered = genesis.clone();
    tampered.fence.snapshot.name = "Other".to_owned();
    tampered.fence.group_id = tampered.fence.derive_group_id().expect("group id");
    tampered.group_id = tampered.fence.group_id.clone();
    tampered.fence.id = tampered.fence.compute_id().expect("id");
    expect_err(
        genesis::verify_genesis(&tampered, &fixture.hub_id(), true),
        "snapshot_mismatch",
    );

    // A different, properly host-signed bundle behind the same fence is caught by the
    // snapshot cross-check (the bundle verifies, but its policy differs from the genesis fence).
    let other_bundle = resign_bundle(&fixture, |body| {
        body.policy.invite_ttl_ms += 1;
    });
    let mut swapped = genesis.clone();
    swapped.bundle = other_bundle;
    expect_err(
        genesis::verify_genesis(&swapped, &fixture.hub_id(), true),
        "snapshot_mismatch",
    );

    // A tampered nonce/group id pair is caught by the core derivation.
    let mut bad_nonce = genesis.clone();
    bad_nonce.genesis_nonce = "99".repeat(32);
    expect_err(
        genesis::verify_genesis(&bad_nonce, &fixture.hub_id(), true),
        "genesis_mismatch",
    );

    let mut bad_group = genesis.clone();
    bad_group.group_id = "99".repeat(32);
    expect_err(
        genesis::verify_genesis(&bad_group, &fixture.hub_id(), true),
        "group_id_mismatch",
    );

    // Wrong as_of / timestamp zero.
    let mut zero_time = genesis.clone();
    zero_time.as_of_ms = 0;
    expect_err(
        genesis::verify_genesis(&zero_time, &fixture.hub_id(), true),
        "invalid_timestamp",
    );
    expect_err(
        genesis::prepare_genesis(
            &bundle,
            &fixture.hub_id(),
            Some(&"ab".repeat(32)),
            Some(0),
            NOW,
        ),
        "invalid_timestamp",
    );
    expect_err(
        genesis::prepare_genesis(
            &bundle,
            &fixture.hub_id(),
            Some("not-a-nonce"),
            Some(AS_OF),
            NOW,
        ),
        "invalid_genesis_nonce",
    );

    // A signature by a non-admin added beside valid admin signatures is refused.
    let mut extra = genesis.clone();
    let payload = extra.fence.signing_payload().expect("payload");
    extra.fence.signatures.push(SignatureEntry::sign(
        &key(0x77),
        util::DOMAIN_FENCE,
        &payload,
    ));
    extra
        .fence
        .signatures
        .sort_by(|a, b| a.signer.cmp(&b.signer));
    expect_err(
        genesis::verify_genesis(&extra, &fixture.hub_id(), true),
        "signer_not_admin",
    );

    // Removing one admin signature leaves an incomplete genesis.
    let mut missing = genesis.clone();
    missing.fence.signatures.pop();
    expect_err(
        genesis::verify_genesis(&missing, &fixture.hub_id(), true),
        "incomplete_genesis",
    );

    // A tampered bundle body breaks its hash first.
    let mut bad_bundle = bundle.clone();
    bad_bundle.body.exported_at_ms += 1;
    expect_err(
        verify_bundle(&bad_bundle, &fixture.hub_id()),
        "bundle_hash_mismatch",
    );

    // A properly re-signed bundle still cannot smuggle an invariant violation.
    let rehashed = resign_bundle(&fixture, |body| {
        let index = body
            .tokens
            .iter()
            .position(|token| token.name == "work-dsh-mcp")
            .expect("work-dsh-mcp migrated");
        body.tokens[index].device_ids = vec![fixture.cph_id()];
    });
    let error = expect_err(
        verify_bundle(&rehashed, &fixture.hub_id()),
        "token_scope_not_member",
    );
    assert!(error.detail.contains(&fixture.cph_id()));
    let rehashed = resign_bundle(&fixture, |body| {
        let index = body
            .tokens
            .iter()
            .position(|token| token.name == "work-dsh-mcp")
            .expect("work-dsh-mcp migrated");
        body.tokens[index].kind = "device".to_owned();
    });
    expect_err(
        verify_bundle(&rehashed, &fixture.hub_id()),
        "invalid_token_kind",
    );
    let rehashed = resign_bundle(&fixture, |body| {
        body.pre_cutover_tokens.pop();
    });
    expect_err(
        verify_bundle(&rehashed, &fixture.hub_id()),
        "pre_cutover_mismatch",
    );
    let rehashed = resign_bundle(&fixture, |body| {
        body.tokens.retain(|token| token.name != "work-dsh-mcp");
        body.pre_cutover_tokens
            .retain(|token| token.name != "work-dsh-mcp");
    });
    verify_bundle(&rehashed, &fixture.hub_id())
        .expect("removing a token consistently is a valid bundle shape");
}

/// Re-sign a mutated bundle body with the fixture host key (to exercise verifier invariants that
/// only a malicious-but-signed bundle could reach).
fn resign_bundle(fixture: &HostFixture, mutate: impl FnOnce(&mut bundle::BundleBody)) -> Bundle {
    let bundle = fixture.export_default();
    let mut body = bundle.body.clone();
    mutate(&mut body);
    let bytes = bundle::canonical_body_bytes(&body).expect("canonical");
    let hash = util::sha256_hex(&bytes);
    let sig = util::sign_domain(&fixture.hub, util::DOMAIN_MIGRATION_BUNDLE, &bytes);
    Bundle {
        format: bundle.format,
        version: bundle.version,
        body,
        signature: bundle::BundleSignature {
            signer: fixture.hub_id(),
            domain: util::DOMAIN_MIGRATION_BUNDLE.to_owned(),
            sig,
        },
        bundle_hash: hash,
    }
}

#[test]
fn old_host_bundle_signature_is_not_genesis_authority() {
    let fixture = HostFixture::new("genesis-old-host-not-admin");
    // The operator chooses three member admins and keeps the old host as a plain member.
    let mut options = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight, &fixture.cph]);
    options.admins = Some(ids(&[&fixture.nine, &fixture.eight, &fixture.cph]));
    let bundle = export_bundle(&options).expect("bundle with explicit non-host admins");
    assert!(!bundle.body.admins.contains(&fixture.hub_id()));

    let nonce = "77".repeat(32);
    let unsigned =
        genesis::prepare_genesis(&bundle, &fixture.hub_id(), Some(&nonce), Some(AS_OF), NOW)
            .expect("prepare");
    let payload = unsigned.fence.signing_payload().expect("payload");

    // The old host's bundle signature over the bundle body is a different domain and payload: it
    // verifies as a bundle signature only and never as a fence signature.
    assert!(verify_domain(
        &bundle.signature.signer,
        &bundle.signature.sig,
        util::DOMAIN_MIGRATION_BUNDLE,
        &bundle::canonical_body_bytes(&bundle.body).expect("bytes"),
    ));
    assert!(!verify_domain(
        &bundle.signature.signer,
        &bundle.signature.sig,
        util::DOMAIN_FENCE,
        &payload,
    ));
    let bundle_sig_as_fence = SignatureEntry {
        signer: fixture.hub_id(),
        sig: bundle.signature.sig.clone(),
    };
    assert!(!crate::group::fence::verify_fence_signature(
        &bundle_sig_as_fence,
        &unsigned.fence
    ));

    // Signing the genesis with the old host key is refused: it is not an admin.
    expect_err(
        genesis::sign_genesis(
            std::slice::from_ref(&unsigned),
            &fixture.hub_id(),
            std::slice::from_ref(&fixture.hub),
            false,
        ),
        "signer_not_admin",
    );

    // Even if someone forces the host signature into the fence, the core refuses it.
    let mut forged = unsigned.clone();
    forged.fence.signatures = vec![bundle_sig_as_fence];
    expect_err(
        genesis::verify_genesis(&forged, &fixture.hub_id(), false),
        "signer_not_admin",
    );

    // The three chosen admins build a valid genesis; the old host is only a member.
    let built = genesis::build_genesis(
        &bundle,
        &fixture.hub_id(),
        &[
            fixture.nine.clone(),
            fixture.eight.clone(),
            fixture.cph.clone(),
        ],
        Some(&nonce),
        Some(AS_OF),
        NOW,
    )
    .expect("non-host admins build genesis");
    let report = genesis::verify_genesis(&built, &fixture.hub_id(), true).expect("valid");
    assert!(!report.admins.contains(&fixture.hub_id()));
    assert!(report.members.contains(&fixture.hub_id()));
    assert_eq!(report.admins.len(), 3);
    // The old host can import this genesis as a member (its identity is a member).
    let backup = fixture.dir.join("backup");
    let imported = genesis::import_genesis(
        &built,
        &fixture.hub_id(),
        &import_options(&fixture.data, Some(backup)),
    )
    .expect("import");
    assert_eq!(imported.device_id, fixture.hub_id());
}

#[test]
fn genesis_rejects_old_host_only_invocations() {
    // The old host cannot bootstrap a hostless group by reusing its old group.json / grant
    // signatures: a valid genesis must be signed by the admin keys, and its nonce/group id are
    // derived by the core.
    let fixture = HostFixture::new("genesis-old-authority");
    let bundle = fixture.export_default();
    let nonce = "33".repeat(32);
    let unsigned =
        genesis::prepare_genesis(&bundle, &fixture.hub_id(), Some(&nonce), Some(AS_OF), NOW)
            .expect("prepare");
    // The old host's key is an admin here, but a raw old-host group/RPC signature cannot stand
    // in for a genesis signature: only the fence-domain signature verifies.
    let mut forged = unsigned.clone();
    forged.fence.signatures = vec![SignatureEntry {
        signer: fixture.hub_id(),
        sig: util::sign_domain(
            &fixture.hub,
            "summrise-console-grant-v1",
            &unsigned.fence.signing_payload().expect("payload"),
        ),
    }];
    expect_err(
        genesis::verify_genesis(&forged, &fixture.hub_id(), false),
        "bad_signature",
    );
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// Legacy authority: refusal proofs and store-namespace isolation
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn legacy_target_refuses_old_host_grants_routes_control_facts_and_subkey_signatures() {
    let root = key(0x51);
    let subkey = key(0x52);
    let target = key(0x53);
    let target_id = id_of(&target);
    let workspace = "08".repeat(16);

    // A genuine epoch-subkey certificate chaining to the old root.
    let certificate =
        summrise_protocol::sign_subkey(&root, 1, &subkey.verifying_key(), NOW - 1_000);
    assert!(certificate
        .verify_root_signature(&root.verifying_key())
        .is_ok());
    assert_eq!(
        certificate.public_key().expect("key"),
        subkey.verifying_key()
    );

    // A genuine subkey-signed console/host grant for this target, valid at epoch 1.
    let grant = summrise_core::grant::Grant {
        device_id: target_id.clone(),
        tools: vec!["state.get".to_owned()],
        expires_at_ms: NOW + 60_000,
        allow_destructive: false,
        nonce: "00112233445566778899aabbccddeeff".to_owned(),
        grant_epoch: 1,
    };
    let grant_signature = subkey.sign(summrise_core::grant::canonical_message(&grant).as_bytes());
    let envelope = summrise_protocol::GrantEnvelope {
        grant,
        signature: util::encode_hex(&grant_signature.to_bytes()),
    };
    assert!(
        summrise_core::grant::verify(
            &envelope.grant,
            &envelope.signature,
            &subkey.verifying_key()
        )
        .is_ok(),
        "the old grant is cryptographically valid old authority"
    );

    // The exact old remote frame shape: {id, mcp, grant, subkey}.
    let old_frame = json!({
        "id": 1,
        "mcp": {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "state.get", "arguments": {}}},
        "grant": serde_json::to_value(&envelope).expect("envelope json"),
        "subkey": certificate.to_value(),
    });
    let refusal = legacy::refuse_legacy_target_frame(&old_frame).expect("old grant refused");
    assert_eq!(refusal.code, LEGACY_GRANT_REFUSED);
    // A grant alone (no cert) is also refused.
    let grant_only =
        json!({"id": 1, "grant": serde_json::to_value(&envelope).expect("envelope json")});
    assert_eq!(
        legacy::refuse_legacy_target_frame(&grant_only)
            .expect("refused")
            .code,
        LEGACY_GRANT_REFUSED
    );

    // A genuine subkey-signed control fact (ControlStateV1) is old host authority too.
    let mut fact =
        summrise_protocol::ControlStateV1::new(&workspace, 1, NOW, &"00".repeat(64)).expect("fact");
    let fact_signature = subkey.sign(fact.canonical_message().as_bytes());
    fact.signature = util::encode_hex(&fact_signature.to_bytes());
    let control_frame = json!({
        "id": 0,
        "control": serde_json::to_value(&fact).expect("fact json"),
        "subkey": certificate.to_value(),
    });
    assert_eq!(
        legacy::refuse_legacy_target_frame(&control_frame)
            .expect("control fact refused")
            .code,
        LEGACY_CONTROL_FACT_REFUSED
    );
    // Root-signed control fact (no subkey) is refused as well.
    let root_fact = json!({"id": 0, "control": {"workspace": workspace, "grant_epoch": 1, "signature": "aa".repeat(64)}});
    assert_eq!(
        legacy::refuse_legacy_target_frame(&root_fact)
            .expect("refused")
            .code,
        LEGACY_CONTROL_FACT_REFUSED
    );
    // A bare ControlStateV1 value is refused even without the frame wrapper.
    assert_eq!(
        legacy::refuse_legacy_target_frame(&serde_json::to_value(&fact).expect("json"))
            .expect("refused")
            .code,
        LEGACY_CONTROL_FACT_REFUSED
    );

    // A subkey certificate on its own is refused.
    assert_eq!(
        legacy::refuse_legacy_target_frame(&json!({"subkey": certificate.to_value()}))
            .expect("refused")
            .code,
        LEGACY_SUBKEY_REFUSED
    );
    // Old one-shot routes are refused.
    assert_eq!(
        legacy::refuse_legacy_target_frame(&json!({"id": 1, "mcp": {}, "route": {"route_grant": {}, "signature": "aa".repeat(64)}, "subkey": certificate.to_value()}))
            .expect("refused")
            .code,
        LEGACY_ROUTE_REFUSED
    );
    // Old principal assertions are refused.
    assert_eq!(
        legacy::refuse_legacy_target_frame(
            &json!({"id": 1, "principal": {"assertion": {}, "proof": {}}})
        )
        .expect("refused")
        .code,
        LEGACY_PRINCIPAL_REFUSED
    );
    // Old console token scopes are refused.
    assert_eq!(
        legacy::refuse_legacy_target_frame(&json!({"id": 1, "token": {"token_id": "aa".repeat(32), "device_id": target_id, "scopes": ["state.get"], "allow_destructive": false}}))
            .expect("refused")
            .code,
        LEGACY_TOKEN_SCOPE_REFUSED
    );
    // Old peer-revocation snapshots are refused.
    assert_eq!(
        legacy::refuse_legacy_target_frame(&json!({"id": 1, "revocations": {"revocations": []}}))
            .expect("refused")
            .code,
        LEGACY_REVOCATIONS_REFUSED
    );
    // Old console-channel members are refused.
    assert_eq!(
        legacy::refuse_legacy_target_frame(&json!({"id": 1, "subscribe": {"session": "s1"}}))
            .expect("refused")
            .code,
        LEGACY_REMOTE_FRAME_REFUSED
    );
    assert_eq!(
        legacy::refuse_legacy_target_frame(&json!({"id": 1, "entry": {"call": {}}}))
            .expect("refused")
            .code,
        LEGACY_REMOTE_FRAME_REFUSED
    );
    // Old host addressing and control documents are refused.
    assert_eq!(
        legacy::refuse_legacy_target_frame(&json!({"host_peer_id": "aa".repeat(32)}))
            .expect("refused")
            .code,
        LEGACY_HOST_ADDRESS_REFUSED
    );
    let old_group_doc = json!({
        "v": 1,
        "name": "Local",
        "hub_peer_id": "aa".repeat(32),
        "hub_device_id": "aa".repeat(32),
        "roles": { "aa".repeat(32): "admin" },
    });
    assert_eq!(
        legacy::refuse_legacy_target_frame(&old_group_doc)
            .expect("refused")
            .code,
        LEGACY_HOST_AUTHORITY_REFUSED
    );

    // Every old host group RPC op is refused as old group traffic.
    for op in OLD_GROUP_OPS {
        let frame = json!({"group": {"op": op, "params": {}, "id": 1}});
        assert_eq!(
            legacy::refuse_legacy_target_frame(&frame)
                .expect("old op refused")
                .code,
            LEGACY_GROUP_RPC_REFUSED,
            "old group op {op} must be refused"
        );
    }
    // Old group ops carry old authority even when nested as the old `mcp` group op.
    assert_eq!(
        legacy::refuse_legacy_target_frame(&json!({"group": {"op": "mcp", "params": {"target": target_id, "fleet_token": "srm_x", "request": {}}, "id": 9}}))
            .expect("refused")
            .code,
        LEGACY_GROUP_RPC_REFUSED
    );

    // Hostless frames are not misclassified: a new envelope with a hostless op passes the shell
    // of the legacy classifier (hostless admission still authenticates it through its own rules).
    assert!(legacy::refuse_legacy_target_frame(
        &json!({"group": {"op": "fence.sync", "params": {}, "id": 1}})
    )
    .is_none());
    assert!(legacy::refuse_legacy_target_frame(
        &json!({"hostless": {"op": "invite.create"}, "fence": "aa".repeat(32)})
    )
    .is_none());
    assert!(legacy::refuse_legacy_target_frame(
        &json!({"token": {"token_id": "aa".repeat(32), "token_hash": "bb".repeat(32)}})
    )
    .is_none());
    // A bare top-level `mcp` member is the old console/host remote frame shape; a hostless
    // marker (hostless/fence/op/token_hash) beside it is not classified as legacy.
    assert_eq!(
        legacy::refuse_legacy_target_frame(&json!({"id": 1, "mcp": {"jsonrpc": "2.0"}}))
            .expect("old remote frame refused")
            .code,
        LEGACY_REMOTE_FRAME_REFUSED
    );
    assert!(legacy::refuse_legacy_target_frame(
        &json!({"id": 1, "mcp": {"jsonrpc": "2.0"}, "hostless": {"op": "mcp.call"}})
    )
    .is_none());

    // Domain separation: none of the old host/subkey signatures verify as a fence signature or
    // as an operation signature under the hostless domains.
    let payload = b"hostless-payload";
    assert!(!verify_domain(
        &certificate.public_key,
        &envelope.signature,
        util::DOMAIN_FENCE,
        payload
    ));
    assert!(!verify_domain(
        &target_id,
        &envelope.signature,
        util::DOMAIN_FENCE,
        payload
    ));
    assert!(!verify_domain(
        &id_of(&root),
        &fact.signature,
        util::DOMAIN_FENCE,
        payload
    ));
    assert!(!verify_domain(
        &id_of(&root),
        &envelope.signature,
        DOMAIN_RECOVERY,
        payload
    ));
}

#[tokio::test]
async fn old_host_store_cannot_open_or_authorize_hostless_namespace() {
    // A real 2.2.0 hub runtime (control role, devices registry, identity) in a temp data dir.
    let hub = crate::entry::test_support::open_hub_fixture("slice5-legacy", |_| {});
    let data = hub.config.data.clone();
    let old_hub_id = hub.runtime.control.hub_node_id().to_owned();

    // Old group.json: hub admin + 9VH/84T old members (no CPH row).
    let fixture = HostFixture::new("slice5-legacy-hostless");
    let nine = key(0x22);
    let eight = key(0x23);
    let _cph = key(0x24);
    let old_group = GroupDoc {
        v: 1,
        name: "Local".to_owned(),
        created_at_ms: NOW - 10_000,
        updated_at_ms: NOW - 1_000,
        hub_peer_id: old_hub_id.clone(),
        hub_device_id: old_hub_id.clone(),
        roles: BTreeMap::from([
            (old_hub_id.clone(), GroupRole::Admin),
            (id_of(&nine), GroupRole::Member),
            (id_of(&eight), GroupRole::Member),
        ]),
        join_codes: Vec::new(),
        pairing_codes: Vec::new(),
        presence: BTreeMap::new(),
    };
    let old_group_path = data.join("control/group.json");
    write_json(
        &old_group_path,
        &serde_json::to_value(&old_group).expect("doc"),
    );
    let old_group_before = fs::read(&old_group_path).expect("old group bytes");

    // A hostless group in the new namespace whose members include a device (cph) that the old
    // host's group/world does not know.
    let allowlist = [&fixture.hub, &fixture.nine, &fixture.eight, &fixture.cph];
    let bundle = export_bundle(&fixture.options(&allowlist)).expect("hostless bundle");
    let hostless = fixture.build(&bundle);
    let hostless_id = id_of(&fixture.cph);
    let ledger = Ledger::new(hostless.fence.clone()).expect("ledger");
    HostlessStore::new(&data)
        .save(&ledger)
        .expect("save hostless ledger");
    let ledger_path = HostlessStore::new(&data).ledger_path();
    let ledger_before = fs::read(&ledger_path).expect("ledger bytes");
    // Writing the hostless namespace did not touch the old host's group document.
    assert_eq!(
        fs::read(&old_group_path).expect("old group bytes"),
        old_group_before
    );

    // The 2.2.0 host opens only its own authority: old roles, old hub id, no hostless members.
    let (host, created) =
        crate::group::GroupHost::open(hub.runtime.control_state.clone(), None, None)
            .expect("old host opens");
    assert!(!created, "existing old group.json is loaded, not re-seeded");
    assert_eq!(host.store().hub_peer_id(), old_hub_id);
    assert_eq!(host.store().role_of(&id_of(&nine)), Some(GroupRole::Member));
    assert_eq!(
        host.store().role_of(&id_of(&eight)),
        Some(GroupRole::Member)
    );
    assert_eq!(
        host.store().role_of(&hostless_id),
        None,
        "a hostless-only member is not an old group member"
    );
    assert_eq!(
        host.store().role_of(&fixture.hub_id()),
        None,
        "the hostless genesis hub has no old-host authority"
    );
    // The 2.2.0 host rewrites its own presence/group file on open (its own behavior); what
    // matters is that its authority comes only from `control/` and it never sees hostless state.
    let old_group_after_open = fs::read(&old_group_path).expect("old group bytes after open");
    assert_eq!(host.store().hub_peer_id(), old_hub_id);

    // The old host refuses a group frame from the hostless-only peer (not enrolled).
    let frame = json!({"group": {"op": "status", "params": {}, "id": 1}});
    let reply = host
        .handle_rpc(&hostless_id, &frame)
        .await
        .expect("group frame answered");
    assert_eq!(reply["group"]["ok"], json!(false));
    assert_eq!(reply["group"]["error"]["code"], json!(codes::NOT_ENROLLED));
    // It still serves its own old member: old authority is a separate, retired world.
    let reply = host
        .handle_rpc(&id_of(&nine), &frame)
        .await
        .expect("group frame answered");
    assert_eq!(reply["group"]["ok"], json!(true));

    // Old-host traffic changed none of its own authority's meaning and never touched the
    // hostless ledger; the hostless document stayed byte-identical throughout.
    let _ = old_group_after_open;
    assert_eq!(fs::read(&ledger_path).expect("ledger bytes"), ledger_before);
    assert_eq!(host.store().role_of(&hostless_id), None);

    // 2.2.0 code paths cannot read the hostless document as authority...
    assert!(serde_json::from_slice::<GroupDoc>(&ledger_before).is_err());
    // ...and a 2.2.0 host with only the hostless ledger still mints its own group from its seed:
    // the hostless document does not become old membership.
    let fresh = TempDir::new("slice5-hostless-only");
    let fresh_data = fresh.join("data");
    fs::create_dir_all(fresh_data.join("control")).expect("control dir");
    fs::create_dir_all(fresh_data.join("group-hostless/v1")).expect("hostless dir");
    write_private(
        &fresh_data.join("group-hostless/v1/ledger.json"),
        &ledger_before,
    );
    let seed = GroupSeed::fresh(&old_hub_id);
    let (old_store, created) =
        GroupStore::open(&fresh_data.join("control"), &seed, NOW).expect("old store creates");
    assert!(created);
    assert!(old_store.role_of(&hostless_id).is_none());
    assert!(old_store.role_of(&id_of(&nine)).is_none());
    assert_eq!(
        fs::read(fresh_data.join("group-hostless/v1/ledger.json")).expect("ledger"),
        ledger_before,
        "old host writes never touch the hostless namespace"
    );

    // A 2.2.0 group.json copied into the hostless ledger path is a closed corrupt-store refusal.
    let crossed = TempDir::new("slice5-crossed-store");
    fs::create_dir_all(crossed.join("group-hostless/v1")).expect("hostless dir");
    write_private(
        &crossed.join("group-hostless/v1/ledger.json"),
        &old_group_before,
    );
    let error = HostlessStore::new(crossed.as_ref())
        .load()
        .expect_err("old doc is not a ledger");
    assert!(matches!(error, StoreError::Corrupt(_)));

    // A hostless ledger copied into control/group.json is not an old group document either.
    let crossed = TempDir::new("slice5-crossed-old");
    fs::create_dir_all(crossed.join("control")).expect("control dir");
    write_private(&crossed.join("control/group.json"), &ledger_before);
    let error = GroupStore::open(&crossed.join("control"), &seed, NOW)
        .expect_err("ledger is not a group doc");
    assert!(matches!(error, crate::group::store::StoreError::Corrupt(_)));

    // A 2.2.0 host data directory with only the old state loads no hostless state.
    let old_only = TempDir::new("slice5-old-only");
    fs::create_dir_all(old_only.join("control")).expect("control dir");
    write_private(&old_only.join("control/group.json"), &old_group_before);
    assert!(HostlessStore::new(old_only.as_ref())
        .load()
        .expect("loads")
        .is_none());
}

#[test]
fn legacy_authority_inventory_and_retirement_move_only_authority() {
    let fixture = HostFixture::new("legacy-retire");
    let facts = inspect_legacy_facts(&fixture.data);
    assert!(facts.hub_role);
    assert!(facts.host_mode);
    assert!(!facts.hostless_state_present);
    let hard: Vec<&str> = facts
        .hard_files
        .iter()
        .map(|file| file.relative_path.as_str())
        .collect();
    assert!(hard.contains(&"control/group.json"));
    assert!(hard.contains(&"control/subkey.seed"));
    assert!(hard.contains(&"secrets/epoch-1.seed"));
    assert!(hard.contains(&"secrets/root.pub"));
    assert!(hard.contains(&"secrets/legacy-credential"));
    assert!(facts
        .advisory_files
        .iter()
        .any(|file| file.relative_path == "control/tokens.json"));
    assert!(facts.identity_id.as_deref() == Some(fixture.hub_id().as_str()));

    // Backup inside the live data directory is refused.
    expect_err(
        retire_legacy_authority(&fixture.data, &fixture.data.join("backup"), NOW),
        "retire_backup_inside_data",
    );

    // Retire: moves control/, secrets/, role.json (when present); keeps identity/audit/transport.
    let backup = fixture.dir.join("offline-backup");
    let report = retire_legacy_authority(&fixture.data, &backup, NOW).expect("retire");
    let moved: Vec<&str> = report
        .moved
        .iter()
        .map(|item| item.relative_path.as_str())
        .collect();
    assert!(moved.contains(&"control"));
    assert!(moved.contains(&"secrets"));
    assert!(report.manifest_path.is_some());
    assert!(backup.join("control/group.json").is_file());
    assert!(backup.join("control/tokens.json").is_file());
    assert!(backup.join("secrets/epoch-1.seed").is_file());
    assert!(backup.join("retirement-manifest.json").is_file());
    assert!(fixture.data.join("identity.key").is_file());
    assert!(fixture.data.join("audit.db").is_file());
    assert!(fixture.data.join("console.json").is_file());
    assert!(!fixture.data.join("control").exists());
    assert!(!fixture.data.join("secrets").exists());

    // The old store bytes are preserved in the backup (not destroyed).
    let backup_group: GroupDoc =
        serde_json::from_slice(&fs::read(backup.join("control/group.json")).expect("read"))
            .expect("old group preserved");
    assert_eq!(backup_group.hub_device_id, fixture.hub_id());

    let manifest: Value = serde_json::from_slice(
        &fs::read(backup.join("retirement-manifest.json")).expect("manifest"),
    )
    .expect("json");
    assert_eq!(manifest["format"], legacy::RETIREMENT_MANIFEST_FORMAT);
    assert_eq!(manifest["retired_at_ms"], NOW);
    assert!(manifest["moved"]
        .as_array()
        .expect("moved")
        .iter()
        .any(|item| item["relative_path"] == "control"));

    // After retirement the data dir is clean, and retiring again is a no-op.
    let after = inspect_legacy_facts(&fixture.data);
    assert!(after.hard_files.is_empty());
    assert!(!after.host_mode);
    assert!(after.identity_id.is_some());
    let again = retire_legacy_authority(&fixture.data, &fixture.dir.join("second-backup"), NOW)
        .expect("no-op");
    assert!(again.moved.is_empty());

    // A non-empty backup directory is refused so backups never mix.
    let fixture = HostFixture::new("legacy-retire-nonempty");
    let backup = fixture.dir.join("nonempty");
    fs::create_dir_all(&backup).expect("dir");
    write_private(&backup.join("existing.txt"), b"x");
    expect_err(
        retire_legacy_authority(&fixture.data, &backup, NOW),
        "retire_backup_unusable",
    );

    // A member with only group-client.json: retirement moves it; identity and transport stay.
    let member = TempDir::new("legacy-retire-member");
    let data = member_data(&member, "9vh", &key(0x22), true);
    let facts = inspect_legacy_facts(&data);
    assert!(!facts.hub_role);
    assert!(!facts.hard_files.is_empty());
    assert!(facts
        .hard_files
        .iter()
        .all(|file| file.relative_path == "group-client.json"));
    let backup = member.join("backup");
    retire_legacy_authority(&data, &backup, NOW).expect("retire member");
    assert!(backup.join("group-client.json").is_file());
    assert!(data.join("identity.key").is_file());
    assert!(data.join("console.json").is_file());
    assert!(inspect_legacy_facts(&data).hard_files.is_empty());
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// Offline anchor: keygen, recovery signing and rotation
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn anchor_keygen_and_inspect_roundtrip() {
    let dir = TempDir::new("anchor-keygen");
    let offline = dir.join("offline");
    let report = anchor::keygen(&offline).expect("keygen");
    assert!(offline.join(anchor::ANCHOR_SEED_FILE).is_file());
    assert!(offline.join(anchor::ANCHOR_PUB_FILE).is_file());
    assert!(report.pubkey.len() == 64);
    assert!(util::parse_pubkey(&report.pubkey).is_some());
    assert_eq!(
        fs::read_to_string(offline.join(anchor::ANCHOR_PUB_FILE))
            .expect("pub")
            .trim(),
        report.pubkey
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(offline.join(anchor::ANCHOR_SEED_FILE))
            .expect("seed metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "anchor seed is owner-only");
    }
    let inspected = anchor::inspect_seed(&offline.join(anchor::ANCHOR_SEED_FILE)).expect("inspect");
    assert_eq!(inspected.pubkey, report.pubkey);
    assert_eq!(inspected.fingerprint, report.fingerprint);
    assert_eq!(
        anchor::fingerprint(&report.pubkey).expect("fingerprint"),
        report.fingerprint
    );

    // Existing anchors are never overwritten.
    expect_err(anchor::keygen(&offline), "anchor_exists");

    // An anchor is never generated inside a runtime data directory.
    let runtime = TempDir::new("anchor-runtime");
    let data = member_data(&runtime, "data", &key(0x21), false);
    expect_err(anchor::keygen(&data), "anchor_in_runtime_dir");
    fs::create_dir_all(runtime.join("fake")).expect("fake dir");
    expect_err(
        anchor::keygen(&runtime.as_ref().join("fake").join("..").join("data")),
        "anchor_in_runtime_dir",
    );

    // A literal public key file reads the same key.
    let pubkey = anchor::read_or_parse_pubkey_file(&offline.join(anchor::ANCHOR_PUB_FILE))
        .expect("pub file");
    assert_eq!(pubkey, report.pubkey);
    let bad = runtime.join("bad.pub");
    write_private(&bad, b"not-a-key\n");
    expect_err(
        anchor::read_or_parse_pubkey_file(&bad),
        "invalid_anchor_key",
    );
}

fn recovery_fence(
    prev: &FenceRecord,
    members: &[String],
    admins: &[String],
    epoch: u64,
    anchor_pubkey: &str,
    member_accept_keys: &[&SigningKey],
    admin_accept_keys: &[&SigningKey],
) -> FenceRecord {
    let mut members = members.to_vec();
    members.sort();
    let mut admins = admins.to_vec();
    admins.sort();
    let snapshot = Snapshot {
        name: prev.snapshot.name.clone(),
        members,
        admins,
        epoch,
        anchor_pubkey: anchor_pubkey.to_owned(),
        policy: prev.snapshot.policy.clone(),
        tokens: Vec::new(),
        revocations: Vec::new(),
    };
    snapshot.validate_shape().expect("recovery snapshot valid");
    let mut fence = FenceRecord {
        v: 1,
        kind: FenceKind::Fence,
        group_id: prev.group_id.clone(),
        generation: prev.generation + 1,
        prev_fence: Some(prev.id.clone()),
        reason: FenceReason::Recovery,
        as_of_ms: prev.as_of_ms + 1_000,
        genesis_nonce: None,
        snapshot,
        ops: Vec::new(),
        signatures: Vec::new(),
        admin_acceptances: Vec::new(),
        member_acceptances: Vec::new(),
        anchor_sig: None,
        id: String::new(),
    };
    fence.id = fence.compute_id().expect("recovery id");
    let payload = fence.signing_payload().expect("recovery payload");
    let mut member_acceptances: Vec<SignatureEntry> = member_accept_keys
        .iter()
        .map(|key| SignatureEntry::sign(key, util::DOMAIN_MEMBER_ACCEPT, &payload))
        .collect();
    member_acceptances.sort_by(|left, right| left.signer.cmp(&right.signer));
    fence.member_acceptances = member_acceptances;
    let mut admin_acceptances: Vec<SignatureEntry> = admin_accept_keys
        .iter()
        .map(|key| SignatureEntry::sign(key, util::DOMAIN_ADMIN_ACCEPT, &payload))
        .collect();
    admin_acceptances.sort_by(|left, right| left.signer.cmp(&right.signer));
    fence.admin_acceptances = admin_acceptances;
    fence
}

#[test]
fn anchor_signs_recovery_rotation_and_next_generation() {
    let fixture = HostFixture::new("anchor-recovery");
    let _bundle = fixture.export_default();

    // The anchor key pair is generated on the offline medium, never in a runtime data dir.
    let dir = TempDir::new("anchor-recovery-offline");
    let offline = dir.join("offline");
    let generated = anchor::keygen(&offline).expect("keygen");
    let mut options = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]);
    options.anchor_pubkey = generated.pubkey.clone();
    let bundle = export_bundle(&options).expect("bundle with offline anchor");
    let genesis = fixture.build(&bundle);
    let genesis_fence = genesis.fence.clone();
    let old_seed = offline.join(anchor::ANCHOR_SEED_FILE);

    // Rotation recovery: add a member and an admin, rotate the anchor to a fresh offline key.
    let new_member = key(0x26);
    let new_admin = key(0x27);
    let new_anchor_dir = dir.join("new-anchor");
    let new_anchor = anchor::keygen(&new_anchor_dir).expect("new anchor keygen");
    let members = {
        let mut list = genesis_fence.snapshot.members.clone();
        list.push(id_of(&new_member));
        list.push(id_of(&new_admin));
        list
    };
    let admins = {
        let mut list = genesis_fence.snapshot.admins.clone();
        list.push(id_of(&new_admin));
        list
    };
    let rotation = recovery_fence(
        &genesis_fence,
        &members,
        &admins,
        2,
        &new_anchor.pubkey,
        &[&new_member, &new_admin],
        &[&new_admin],
    );
    // Proposal wrapper as exported for the offline ceremony.
    let proposal_path = dir.join("recovery-proposal.json");
    write_json(
        &proposal_path,
        &json!({
            "format": anchor::RECOVERY_PROPOSAL_FORMAT,
            "version": anchor::RECOVERY_PROPOSAL_VERSION,
            "prev_fence": serde_json::to_value(&genesis_fence).expect("fence"),
            "fence": serde_json::to_value(&rotation).expect("fence"),
        }),
    );
    let (prev, proposal) =
        anchor::read_recovery_proposal(&proposal_path, None).expect("read proposal");
    assert_eq!(prev.id, genesis_fence.id);

    // The outgoing anchor signs; the recovery is validated by the core as the new head.
    let (signed, report) =
        anchor::sign_recovery(&prev, &proposal, &old_seed).expect("sign recovery");
    assert!(report.rotated);
    assert_eq!(report.previous_epoch, 1);
    assert_eq!(report.new_epoch, 2);
    assert_eq!(report.signed_by_anchor, generated.pubkey);
    assert_eq!(report.anchor_after, new_anchor.pubkey);
    assert_eq!(report.accepted_members, {
        let mut list = vec![id_of(&new_member), id_of(&new_admin)];
        list.sort();
        list
    });
    assert_eq!(report.accepted_admins, vec![id_of(&new_admin)]);
    assert!(signed.anchor_sig.is_some());
    assert!(crate::group::fence::verify_recovery_anchor(
        &generated.pubkey,
        &signed
    ));
    let verified = anchor::verify_recovery(&prev, &signed, None).expect("verify signed recovery");
    assert!(verified.rotated);

    // The whole chain resolves through the state core: genesis -> rotation.
    let mut ledger = Ledger::new(genesis_fence.clone()).expect("genesis ledger");
    ledger
        .insert_fence(signed.clone())
        .expect("insert recovery");
    let resolved = ledger.resolve().expect("resolve chain");
    assert_eq!(
        resolved.chain,
        vec![genesis_fence.id.clone(), signed.id.clone()]
    );
    assert_eq!(resolved.head.id, signed.id);
    assert_eq!(resolved.snapshot.anchor_pubkey, new_anchor.pubkey);
    assert_eq!(resolved.snapshot.epoch, 2);
    assert!(resolved.snapshot.tokens.is_empty());
    assert_eq!(resolved.snapshot.members, {
        let mut list = genesis_fence.snapshot.members.clone();
        list.push(id_of(&new_member));
        list.push(id_of(&new_admin));
        list.sort();
        list
    });

    // Wrong seed, stale prev and missing acceptance are each refused.
    let new_seed = new_anchor_dir.join(anchor::ANCHOR_SEED_FILE);
    expect_err(
        anchor::sign_recovery(&prev, &proposal, &new_seed),
        "anchor_key_mismatch",
    );
    let mut stale = proposal.clone();
    stale.prev_fence = Some("99".repeat(32));
    expect_err(
        anchor::sign_recovery(&prev, &stale, &old_seed),
        "stale_prev_fence",
    );
    let no_acceptance = recovery_fence(
        &genesis_fence,
        &members,
        &admins,
        2,
        &new_anchor.pubkey,
        &[&new_member],
        &[&new_admin],
    );
    expect_err(
        anchor::sign_recovery(&prev, &no_acceptance, &old_seed),
        "missing_acceptance",
    );
    let mut bad_acceptance = rotation.clone();
    bad_acceptance.member_acceptances[0].sig = "00".repeat(64);
    expect_err(
        anchor::sign_recovery(&prev, &bad_acceptance, &old_seed),
        "bad_acceptance",
    );
    expect_err(
        anchor::sign_recovery(&prev, &signed, &old_seed),
        "recovery_already_signed",
    );

    // A recovery fence cannot carry admin signatures or admin-fence reasons.
    let mut as_admin = rotation.clone();
    as_admin.reason = FenceReason::EpochBump;
    as_admin.anchor_sig = Some("00".repeat(64));
    expect_err(
        anchor::sign_recovery(&prev, &as_admin, &old_seed),
        "recovery_invalid",
    );

    // First generation handoff: the new anchor now signs the next recovery (epoch 3).
    let next = recovery_fence(
        &signed,
        &signed.snapshot.members,
        &signed.snapshot.admins,
        3,
        &new_anchor.pubkey,
        &[],
        &[],
    );
    // The old anchor cannot sign after rotation; the new anchor can.
    expect_err(
        anchor::sign_recovery(&signed, &next, &old_seed),
        "anchor_key_mismatch",
    );
    let (next_signed, next_report) =
        anchor::sign_recovery(&signed, &next, &new_seed).expect("new anchor signs");
    assert!(!next_report.rotated);
    assert_eq!(next_report.previous_epoch, 2);
    assert_eq!(next_report.new_epoch, 3);
    ledger
        .insert_fence(next_signed.clone())
        .expect("insert next");
    let resolved = ledger.resolve().expect("resolve next");
    assert_eq!(resolved.head.id, next_signed.id);
    assert_eq!(resolved.snapshot.epoch, 3);

    // Non-rotation reset (re-admit an old member) is also valid: anchor stays with the new key.
    let readmitted = key(0x28);
    let reset = recovery_fence(
        &next_signed,
        &{
            let mut list = next_signed.snapshot.members.clone();
            list.push(id_of(&readmitted));
            list
        },
        &next_signed.snapshot.admins,
        4,
        &new_anchor.pubkey,
        &[&readmitted],
        &[],
    );
    let (reset_signed, reset_report) =
        anchor::sign_recovery(&next_signed, &reset, &new_seed).expect("reset signed");
    assert!(!reset_report.rotated);
    assert_eq!(reset_report.accepted_members, vec![id_of(&readmitted)]);
    ledger.insert_fence(reset_signed).expect("insert reset");

    // An anchor equal to a member id is refused by the state core's snapshot validation.
    let mut colliding = genesis_fence.snapshot.clone();
    colliding.anchor_pubkey = id_of(&fixture.hub);
    let collision = colliding
        .validate_shape()
        .expect_err("member key as anchor refused");
    assert_eq!(collision.code, "anchor_key_collision");

    // `anchor-head` exports the current canonical head from a synced member's ledger.
    let member = TempDir::new("anchor-head");
    let data = member_data(&member, "member", &fixture.hub, false);
    let mut saved = Ledger::new(genesis_fence.clone()).expect("genesis");
    saved.insert_fence(signed.clone()).expect("rotation");
    HostlessStore::new(&data).save(&saved).expect("save ledger");
    let head = anchor::canonical_head_from_ledger(&data, None).expect("head");
    assert_eq!(head.id, signed.id);
    expect_err(
        anchor::canonical_head_from_ledger(&data, Some(&genesis_fence.id)),
        "fence_not_canonical",
    );

    // Bare-fence proposals require --prev-fence; embedded/override mismatch is refused.
    let bare = dir.join("bare-fence.json");
    write_json(&bare, &serde_json::to_value(&rotation).expect("fence"));
    expect_err(
        anchor::read_recovery_proposal(&bare, None),
        "recovery_missing_prev",
    );
    let (read_prev, read_fence) = anchor::read_recovery_proposal(
        &bare,
        Some(&{
            let prev_path = dir.join("prev.json");
            write_json(
                &prev_path,
                &serde_json::to_value(&genesis_fence).expect("fence"),
            );
            prev_path
        }),
    )
    .expect("bare + prev");
    assert_eq!(read_prev.id, genesis_fence.id);
    assert_eq!(read_fence.id, rotation.id);
    // A different override disagrees with the embedded prev.
    let other_prev = dir.join("other-prev.json");
    let mut other = genesis_fence.clone();
    other.as_of_ms += 1;
    other.id = other.compute_id().expect("id");
    write_json(&other_prev, &serde_json::to_value(&other).expect("fence"));
    expect_err(
        anchor::read_recovery_proposal(&proposal_path, Some(&other_prev)),
        "recovery_mismatch",
    );
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// Executable rollback plan
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn rollback_plan_clean_restore_before_any_hostless_admin_write() {
    let fixture = HostFixture::new("rollback-clean");
    let bundle = fixture.export_default();
    let genesis = fixture.build(&bundle);

    let members = TempDir::new("rollback-clean-data");
    let data = member_data(&members, "hub", &fixture.hub, false);
    let backup = members.join("backup");
    genesis::import_genesis(
        &genesis,
        &fixture.hub_id(),
        &import_options(&data, Some(backup)),
    )
    .expect("import");

    let plan =
        rollback::build_rollback_plan(&bundle, &genesis, &fixture.hub_id(), &data, NOW + 1_000)
            .expect("plan");
    assert_eq!(plan.format, rollback::ROLLBACK_PLAN_FORMAT);
    assert_eq!(plan.rollback_class, "clean");
    assert_eq!(plan.rollback_option, "clean_restore");
    assert!(!plan.hostless_admin_writes);
    assert!(plan.hostless_ledger_present);
    assert_eq!(plan.canonical_chain_length, 1);
    assert_eq!(plan.hostless_ops_applied, 0);
    assert_eq!(plan.last_hostless_fence, genesis.fence.id);
    assert_eq!(plan.genesis_id, genesis.fence.id);
    assert_eq!(plan.group_id, genesis.group_id);
    assert_eq!(plan.bundle_epoch, 1);
    assert_eq!(plan.hostless_epoch, 1);
    assert_eq!(plan.bundle_hash, bundle.bundle_hash);
    // No hostless admin write: nothing was revoked and nothing was minted hostless.
    assert!(plan.revoked_during_hostless.is_empty());
    assert!(plan.hostless_minted_lost.is_empty());
    // The named rollback list is still every pre-cutover token, for option (b) accounting.
    assert_eq!(plan.revoke_on_restored_host.len(), 5);
    assert!(plan
        .revoke_on_restored_host
        .iter()
        .any(|token| token.name == "work-dsh-mcp"));
    assert_eq!(
        plan.device_kind_replacement_required
            .iter()
            .map(|token| token.name.as_str())
            .collect::<Vec<_>>(),
        vec!["local-84t"]
    );
    assert_eq!(plan.re_enroll_members.len(), 3);
    assert_eq!(plan.leave_host_mode_required, plan.re_enroll_members);
    assert!(!plan.option_a.available);
    assert!(!plan.option_a.canary_available);
    assert!(!plan.option_a.selected);
    assert!(!plan.option_a.requires.is_empty());
    assert!(plan.steps.iter().any(|step| step.contains("clean restore")));
    assert!(plan
        .steps
        .iter()
        .any(|step| step.contains("Option (a) alternative")));
    assert!(plan
        .evidence_to_record
        .iter()
        .any(|line| line.contains(&bundle.bundle_hash)));
    assert!(plan
        .evidence_to_record
        .iter()
        .any(|line| line.contains(&genesis.group_id)));

    // Rollback check: the imported member has no 2.2.0 host-mode authority, so it is clean.
    let backup_member = members.join("member-backup");
    let member = member_data(&members, "9vh", &fixture.nine, true);
    // Before retirement the host-mode group-client is present -> not clean.
    let refused = rollback::rollback_check(
        std::slice::from_ref(&member),
        &bundle,
        &genesis,
        &fixture.hub_id(),
    )
    .expect("rollback check before member retirement");
    assert!(!refused.clean);
    assert_eq!(
        refused.dirs[0].hard_files,
        vec!["group-client.json".to_owned()]
    );
    assert!(refused.dirs[0].host_mode);
    genesis::import_genesis(
        &genesis,
        &fixture.hub_id(),
        &import_options(&member, Some(backup_member)),
    )
    .expect("member import");
    let clean = rollback::rollback_check(
        &[data.clone(), member.clone()],
        &bundle,
        &genesis,
        &fixture.hub_id(),
    )
    .expect("rollback check after retirement");
    assert!(clean.clean);
    assert!(clean
        .dirs
        .iter()
        .all(|dir| dir.clean && dir.hard_files.is_empty()));
    assert!(clean.dirs.iter().all(|dir| dir.hostless_state_present));
    assert_eq!(
        clean.dirs[0].identity_id.as_deref(),
        Some(fixture.hub_id().as_str())
    );
}

#[test]
fn rollback_plan_lossy_names_revocations_tombstones_and_lost_tokens() {
    let fixture = HostFixture::new("rollback-lossy");
    let bundle = fixture.export_default();
    let genesis = fixture.build(&bundle);

    let temp = TempDir::new("rollback-lossy-data");
    let data = member_data(&temp, "hub", &fixture.hub, false);
    let backup = temp.join("backup");
    genesis::import_genesis(
        &genesis,
        &fixture.hub_id(),
        &import_options(&data, Some(backup)),
    )
    .expect("import");

    // Hostless admin writes: revoke two migrated pre-cutover tokens (one expiring, one
    // never-expiring) and mint one fresh hostless token.
    let future_id = token_id("future-fleet");
    let future_expiry = NOW + 100_000;
    let legacy_id = token_id("legacy-fleet");
    let minted_id = util::sha256_hex(b"fixture-minted-token-id");
    let minted_hash = util::sha256_hex(b"fixture-minted-token-hash");
    let revoke_future = OpRecord::sign(
        &fixture.hub,
        &genesis.group_id,
        &genesis.fence.id,
        &[],
        json!({"kind": "token_revoke", "token_id": future_id}),
    )
    .expect("revoke future op");
    let revoke_legacy = OpRecord::sign(
        &fixture.hub,
        &genesis.group_id,
        &genesis.fence.id,
        &[],
        json!({"kind": "token_revoke", "token_id": legacy_id}),
    )
    .expect("revoke legacy op");
    let mint = OpRecord::sign(
        &fixture.hub,
        &genesis.group_id,
        &genesis.fence.id,
        &[],
        json!({
            "kind": "token_mint",
            "token_id": minted_id,
            "name": "hostless-minted",
            "token_hash": minted_hash,
            "device_ids": [fixture.nine_id()],
            "tools": ["state.get"],
            "allow_destructive": false,
            "expires_at_ms": null,
        }),
    )
    .expect("mint op");
    let mut ledger = read_ledger(&data);
    ledger.insert_op(revoke_future).expect("insert revoke");
    ledger.insert_op(revoke_legacy).expect("insert revoke");
    ledger.insert_op(mint).expect("insert mint");
    HostlessStore::new(&data)
        .save(&ledger)
        .expect("save ledger");

    // Core tombstone facts: the expiry is copied from the revoked token (Some for the expiring
    // token, None for the never-expiring one).
    let live = read_ledger(&data).live(NOW).expect("live");
    assert_eq!(live.applied_ops.len(), 3);
    let tombstone_future = live
        .snapshot
        .revocations
        .iter()
        .find(|revocation| revocation.token_id == future_id)
        .expect("future token tombstoned");
    assert_eq!(tombstone_future.token_hash, token_hash("future-fleet"));
    assert_eq!(tombstone_future.expires_at_ms, Some(future_expiry));
    let tombstone_legacy = live
        .snapshot
        .revocations
        .iter()
        .find(|revocation| revocation.token_id == legacy_id)
        .expect("legacy token tombstoned");
    assert_eq!(tombstone_legacy.expires_at_ms, None);
    assert!(live
        .snapshot
        .tokens
        .iter()
        .any(|token| token.id == minted_id));
    assert!(live
        .snapshot
        .tokens
        .iter()
        .all(|token| token.id != future_id && token.id != legacy_id));

    let plan =
        rollback::build_rollback_plan(&bundle, &genesis, &fixture.hub_id(), &data, NOW + 2_000)
            .expect("plan");
    assert_eq!(plan.rollback_class, "lossy");
    assert_eq!(plan.rollback_option, "b");
    assert!(plan.hostless_admin_writes);
    assert_eq!(plan.canonical_chain_length, 1);
    assert_eq!(plan.hostless_ops_applied, 3);
    assert_eq!(plan.hostless_epoch, 1);
    assert_eq!(plan.last_hostless_fence, genesis.fence.id);

    // Named option-(b) list: every pre-cutover token, sorted by id.
    let expected_pre: Vec<String> = bundle
        .body
        .pre_cutover_tokens
        .iter()
        .map(|token| token.id.clone())
        .collect();
    let named: Vec<String> = plan
        .revoke_on_restored_host
        .iter()
        .map(|token| token.id.clone())
        .collect();
    assert_eq!(named, expected_pre);
    assert_eq!(named.len(), 5);

    // The subset revoked during the hostless period is derived from the live state/tombstones.
    let revoked: Vec<&str> = plan
        .revoked_during_hostless
        .iter()
        .map(|token| token.name.as_str())
        .collect();
    let expected_revoked: Vec<&str> = bundle
        .body
        .pre_cutover_tokens
        .iter()
        .filter(|token| token.name == "future-fleet" || token.name == "legacy-fleet")
        .map(|token| token.name.as_str())
        .collect();
    assert_eq!(revoked, expected_revoked);
    // Fresh hostless tokens are lost on rollback.
    assert_eq!(plan.hostless_minted_lost.len(), 1);
    assert_eq!(plan.hostless_minted_lost[0].id, minted_id);
    assert_eq!(plan.hostless_minted_lost[0].name, "hostless-minted");

    // Steps name the executable option-(b) actions and the leave-host-mode check.
    assert!(plan
        .steps
        .iter()
        .any(|step| step.contains("revoke each named pre-cutover token")));
    assert!(plan
        .steps
        .iter()
        .any(|step| step.contains("Re-enroll every member")));
    assert!(plan
        .steps
        .iter()
        .any(|step| step.contains("rollback-check")));
    assert!(plan
        .evidence_to_record
        .iter()
        .any(|line| line.contains("rollback class: lossy")));
    assert!(plan
        .evidence_to_record
        .iter()
        .any(|line| line.contains(&future_id)));
}

#[test]
fn rollback_plan_refuses_a_ledger_from_another_genesis() {
    let fixture = HostFixture::new("rollback-mismatch");
    let bundle = fixture.export_default();
    let first = genesis::build_genesis(
        &bundle,
        &fixture.hub_id(),
        &[
            fixture.hub.clone(),
            fixture.nine.clone(),
            fixture.eight.clone(),
        ],
        Some(&"ab".repeat(32)),
        Some(AS_OF),
        NOW,
    )
    .expect("first genesis");
    let second = genesis::build_genesis(
        &bundle,
        &fixture.hub_id(),
        &[
            fixture.hub.clone(),
            fixture.nine.clone(),
            fixture.eight.clone(),
        ],
        Some(&"cd".repeat(32)),
        Some(AS_OF),
        NOW,
    )
    .expect("second genesis");
    let temp = TempDir::new("rollback-mismatch-data");
    let data = member_data(&temp, "hub", &fixture.hub, false);
    genesis::import_genesis(&first, &fixture.hub_id(), &import_options(&data, None))
        .expect("import first");
    let error = expect_err(
        rollback::build_rollback_plan(&bundle, &second, &fixture.hub_id(), &data, NOW),
        "rollback_ledger_mismatch",
    );
    assert!(error
        .detail
        .contains("refusing to plan a rollback across migrations"));

    // A genesis built from another bundle cannot be paired with this bundle.
    let other_bundle = {
        let mut options = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]);
        options.now_ms = NOW + 1;
        export_bundle(&options).expect("other bundle")
    };
    expect_err(
        rollback::build_rollback_plan(&other_bundle, &first, &fixture.hub_id(), &data, NOW),
        "rollback_mismatch",
    );

    // A rollback plan needs a complete genesis (the cutover imported one).
    let unsigned = genesis::prepare_genesis(
        &bundle,
        &fixture.hub_id(),
        Some(&"ef".repeat(32)),
        Some(AS_OF),
        NOW,
    )
    .expect("prepare");
    expect_err(
        rollback::build_rollback_plan(&bundle, &unsigned, &fixture.hub_id(), &data, NOW),
        "incomplete_genesis",
    );
}

// Keep the direct core imports exercised: the migration snapshot and a core-built genesis agree
// on the exact token record shape (hash preserved, no plaintext/last-used carried).
#[test]
fn migration_snapshot_matches_core_genesis_builder() {
    let fixture = HostFixture::new("core-equivalence");
    let bundle = fixture.export_default();
    let snapshot = snapshot_from_bundle(&bundle.body).expect("snapshot");
    let nonce = "ab".repeat(32);
    let core = core_build_genesis(
        &[&fixture.hub, &fixture.nine, &fixture.eight],
        &snapshot.name,
        &snapshot.members,
        snapshot.epoch,
        AS_OF,
        &snapshot.anchor_pubkey,
        snapshot.policy.clone(),
        snapshot.tokens.clone(),
        &nonce,
    )
    .expect("core genesis");
    let built = fixture.build(&bundle);
    assert_eq!(core.id, built.fence.id);
    assert_eq!(core.group_id, built.group_id);
    assert_eq!(core.snapshot, snapshot);
    assert_eq!(core.genesis_nonce.as_deref(), Some(nonce.as_str()));
    let migrated: Vec<&TokenRecord> = snapshot.tokens.iter().collect();
    assert!(migrated.iter().all(|token| token.epoch == snapshot.epoch));
    assert!(migrated
        .iter()
        .any(|token| token.token_hash == token_hash("work-dsh-mcp")));
    assert!(migrated.len() <= MAX_TOKENS);
    // HostFixture has 5 devices, 3 members: the state core caps are not exceeded.
    assert!(snapshot.members.len() <= crate::group::fence::MAX_MEMBERS);
    // The hoststore read keeps the old 5 device rows and ignored none (single workspace).
    let store = hoststore::read_host_store(&fixture.data, None).expect("read store");
    assert_eq!(store.devices.len(), 5);
    assert_eq!(store.ignored_device_rows, 0);
    assert_eq!(store.ignored_token_rows, 0);
    assert_eq!(store.legacy_admin_ids().len(), 3);
    assert!(store.device(&fixture.hub_id()).is_some());
    assert_eq!(store.host_device_id(), fixture.hub_id());
    assert_eq!(store.workspace.grant_epoch, 1);
    assert_eq!(store.workspace.id, fixture.workspace);
    let _ = store.control_dir;
    let _ = store.audit;
    let _ = store.tokens.len();
}
