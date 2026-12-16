//! The identity custody seam (`summrise_control::identity`): login-code custody (hash-only,
//! two-minute default TTL, spend-once), operator token loading/verification, and the wire
//! shapes the hub entry exchanges with the control role.

mod common;

use std::sync::Arc;

use common::*;
use ed25519_dalek::Verifier as _;
use summrise_control::config::LOGIN_CODE_TTL_MS;
use summrise_control::identity::{
    load_operator_token, mint_login_code, verify_operator_token, ControlIdentity, ControlRefusal,
    EntryCredential, ExchangeCredential, Identity, IdentityError, LoginCodeCustody, LoginCodeError,
    OperatorTokenError, RefreshCustody, RefreshError, RefreshReply, RefreshRow,
    UnavailableIdentity, DEFAULT_LOGIN_CODE_TTL_MS, LOGIN_CODE_FILE, MAX_REFRESH_ROWS,
    REFRESH_FILE, REFRESH_LIFETIME_MS,
};
use summrise_control::tokens::TokenScope;
use summrise_control::workspace::{Role, WorkspaceId};
use summrise_protocol::principal::{Audience, Role as ClaimRole};
use summrise_protocol::AssertionEnvelope;

const HOLDER_SEED: [u8; 32] = [0x55; 32];

/// A real Ed25519 public key as the entry's holder: 64 lowercase hex naming a curve point.
fn holder() -> String {
    hex::encode(
        &ed25519_dalek::SigningKey::from_bytes(&HOLDER_SEED)
            .verifying_key()
            .to_bytes(),
    )
}

/// The typed operator token the fixture's operator.token file holds.
fn operator_token() -> String {
    "5a".repeat(32)
}

fn write_operator_token(fixture: &Fixture, token: &str) {
    let path = &fixture.cfg.operator_token_file;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("the operator token directory");
    }
    std::fs::write(path, format!("{token}\n")).expect("the operator token file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .expect("chmod operator.token 0600");
    }
}

/// The live identity over the fixture's opened control role, on the fixture clock.
fn identity(fixture: &Fixture) -> Identity {
    let clock: Arc<dyn summrise_control::serve::Clock> = fixture.clock.clone();
    Identity::open_with_clock(Arc::clone(&fixture.role), clock).expect("the identity opens")
}

/// The rows persisted in `<control>/refresh.json`.
fn refresh_rows(fixture: &Fixture) -> Vec<RefreshRow> {
    RefreshCustody::open(fixture.control_dir())
        .expect("the custody opens")
        .rows()
        .expect("the rows read")
}

/// Verify one minted credential's assertion offline under the fixture's epoch subkey, and return
/// the parsed envelope for claim assertions.
fn verify_credential(fixture: &Fixture, credential: &EntryCredential) -> AssertionEnvelope {
    let envelope = AssertionEnvelope::from_value(
        &serde_json::from_str(&credential.assertion).expect("assertion JSON"),
    )
    .expect("an assertion envelope");
    let certificate = credential.subkey.as_ref().expect("a subkey certificate");
    let signer = certificate
        .verify_chain(
            &fixture.root.verifying_key(),
            fixture.role.grant_epoch(),
            envelope.assertion.grant_epoch,
            common::NOW,
        )
        .expect("the certificate chains to the fixture root");
    assert_eq!(signer, fixture.subkey.verifying_key());
    let signature = ed25519_dalek::Signature::from_bytes(
        &hex::decode_64(&envelope.signature).expect("a 64-byte signature"),
    );
    signer
        .verify(
            envelope.assertion.canonical_message().as_bytes(),
            &signature,
        )
        .expect("the epoch subkey signed the assertion");
    envelope
}

#[test]
fn login_code_custody_hashes_on_disk_and_spends_once_with_a_two_minute_ttl() {
    assert_eq!(LOGIN_CODE_TTL_MS, 120_000);
    assert_eq!(DEFAULT_LOGIN_CODE_TTL_MS, 120_000);
    let dir = TempDir::new("login-code");
    let custody = LoginCodeCustody::new(dir.path());
    assert_eq!(custody.ttl_ms(), 120_000);
    let workspace = WorkspaceId::mint();

    let minted = custody.mint(&workspace, NOW).expect("code mints");
    assert_eq!(minted.code.len(), 64);
    assert_eq!(minted.expires_at_ms, NOW + 120_000);
    let path = dir.path().join(LOGIN_CODE_FILE);
    let stored = std::fs::read_to_string(&path).expect("custody file written");
    // The plaintext code never touches the disk: only its hash and the facts.
    assert!(!stored.contains(&minted.code), "plaintext leaked: {stored}");
    assert!(stored.contains(&workspace.as_hex()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "login.code must be private");
    }
    assert!(
        !path.with_extension("bak").exists()
            && !std::path::Path::new(&format!("{}.bak", path.display())).exists(),
        "no backup file may hold the code"
    );

    // A wrong code does not burn the real one; a foreign workspace is refused likewise.
    assert_eq!(
        custody.spend(&"00".repeat(32), &workspace, NOW + 1),
        Err(LoginCodeError::Mismatch)
    );
    assert!(
        path.exists(),
        "a wrong code leaves the custody file in place"
    );
    assert_eq!(
        custody.spend(&minted.code, &WorkspaceId::mint(), NOW + 1),
        Err(LoginCodeError::ForeignWorkspace)
    );
    assert!(
        path.exists(),
        "a foreign workspace leaves the custody file in place"
    );

    // The right code spends once and removes the file.
    assert_eq!(custody.spend(&minted.code, &workspace, NOW + 2), Ok(()));
    assert!(!path.exists(), "a successful spend removes the file");
    assert_eq!(
        custody.spend(&minted.code, &workspace, NOW + 3),
        Err(LoginCodeError::Missing)
    );
}

#[test]
fn login_code_custody_expires_and_removes_the_file_and_refuses_a_foreign_mint() {
    let dir = TempDir::new("login-expire");
    let custody = LoginCodeCustody::with_ttl(dir.path(), 1_000);
    let workspace = WorkspaceId::mint();
    let minted = custody.mint(&workspace, NOW).expect("code mints");
    assert_eq!(minted.expires_at_ms, NOW + 1_000);
    assert_eq!(
        custody.spend(&minted.code, &workspace, NOW + 1_000),
        Err(LoginCodeError::Expired),
        "the expiry boundary is exclusive: a code expiring at now is expired"
    );
    assert!(!custody.path().exists(), "an expired code is removed");

    // A second mint replaces the first: only the newest code spends.
    let first = custody.mint(&workspace, NOW).expect("first mint");
    let second = custody.mint(&workspace, NOW + 10).expect("second mint");
    assert_eq!(
        custody.spend(&first.code, &workspace, NOW + 20),
        Err(LoginCodeError::Mismatch)
    );
    assert_eq!(custody.spend(&second.code, &workspace, NOW + 20), Ok(()));

    // Error codes are the closed identity vocabulary: every spend refusal is the one
    // `bad_credential`; only a storage fault is `control_identity_unavailable`.
    for error in [
        LoginCodeError::Missing,
        LoginCodeError::Mismatch,
        LoginCodeError::Expired,
        LoginCodeError::ForeignWorkspace,
    ] {
        assert_eq!(error.code(), "bad_credential", "{error:?}");
    }
    assert_eq!(
        LoginCodeError::Storage.code(),
        "control_identity_unavailable"
    );
}

#[cfg(unix)] // the mode rules it asserts are the Unix permission check (`InsecurePermissions`)
#[test]
fn operator_token_loads_and_verifies_constant_time_with_mode_and_shape_rules() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("operator-token");
    let path = dir.path().join("operator.token");
    let token = hex::encode(&[0x5au8; 32]);
    std::fs::write(&path, format!("{token}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(load_operator_token(&path).expect("loads"), [0x5au8; 32]);
    assert_eq!(verify_operator_token(&path, &token), Ok(()));
    assert_eq!(verify_operator_token(&path, &token.to_uppercase()), Ok(()));
    assert_eq!(
        verify_operator_token(&path, &"00".repeat(32)),
        Err(OperatorTokenError::Mismatch)
    );
    assert_eq!(OperatorTokenError::Mismatch.code(), "bad_credential");

    // A token file readable by the group/others is a configuration fault, not a bad credential.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let error = load_operator_token(&path).expect_err("insecure mode refused");
    assert!(
        matches!(error, OperatorTokenError::InsecurePermissions(0o644)),
        "{error:?}"
    );
    assert!(error.is_config_fault());
    // The wire code is the same closed `bad_credential`; the config-fault flag is for the
    // hub entry's logging/health, not for the caller-facing answer.
    assert_eq!(error.code(), "bad_credential");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

    // Malformed shape: wrong length or non-hex.
    std::fs::write(&path, "abcd\n").unwrap();
    assert!(matches!(
        load_operator_token(&path),
        Err(OperatorTokenError::MalformedFile)
    ));
    std::fs::write(&path, format!("{}\n", "zz".repeat(32))).unwrap();
    assert!(matches!(
        load_operator_token(&path),
        Err(OperatorTokenError::MalformedFile)
    ));

    // A missing file is a configuration fault too.
    let missing = dir.path().join("absent.token");
    assert!(matches!(
        load_operator_token(&missing),
        Err(OperatorTokenError::Unreadable)
    ));
    assert!(load_operator_token(&missing).unwrap_err().is_config_fault());
}

#[test]
fn exchange_and_refresh_reply_shapes_are_the_hub_entry_wire_contract() {
    assert_eq!(
        ExchangeCredential::Token("srm_x").to_value(),
        serde_json::json!({"token": "srm_x"})
    );
    assert_eq!(
        ExchangeCredential::Code("abc").to_value(),
        serde_json::json!({"code": "abc"})
    );

    // Build a real certificate so EntryCredential serializes the exact wire keys.
    let root = ed25519_dalek::SigningKey::from_bytes(&[0x31; 32]);
    let subkey = ed25519_dalek::SigningKey::from_bytes(&[0x32; 32]);
    let cert = summrise_protocol::sign_subkey(&root, 1, &subkey.verifying_key(), NOW);
    let credential = EntryCredential {
        assertion: "assertion".into(),
        refresh: format!("summrise_refresh_{}", "ab".repeat(32)),
        expires_at_ms: NOW + 3_600_000,
        principal_id: "00".repeat(16),
        workspace: "cd".repeat(16),
        role: Role::Admin,
        epoch: 1,
        subkey: Some(cert.clone()),
    };
    let value = credential.to_value();
    assert_eq!(value["assertion"], "assertion");
    assert_eq!(
        value["refresh"],
        format!("summrise_refresh_{}", "ab".repeat(32))
    );
    assert_eq!(value["expires_at_ms"], NOW + 3_600_000);
    assert_eq!(value["principal_id"], "00".repeat(16));
    assert_eq!(value["workspace"], "cd".repeat(16));
    assert_eq!(value["role"], "admin");
    assert_eq!(value["epoch"], 1);
    assert_eq!(value["subkey"]["epoch"], 1);
    // Serializing the credential directly produces the same wire object.
    assert_eq!(serde_json::to_value(&credential).unwrap(), value);
    // A subkey-less credential omits the member rather than writing null.
    let root_path = EntryCredential {
        subkey: None,
        ..credential
    };
    assert!(root_path.to_value().get("subkey").is_none());
    assert_eq!(root_path.to_value()["role"], "admin");

    let reply = RefreshReply::Credential(root_path.clone());
    assert_eq!(reply.to_value(), root_path.to_value());
    assert_eq!(serde_json::to_value(&reply).unwrap(), root_path.to_value());
    assert_eq!(
        RefreshReply::Revoked.to_value(),
        serde_json::json!({"revoked": true})
    );
    assert_eq!(
        serde_json::to_value(&RefreshReply::Revoked).unwrap(),
        serde_json::json!({"revoked": true})
    );
    assert_eq!(ControlRefusal::BadCredential.code(), "bad_credential");
    assert_eq!(ControlRefusal::BadRefresh.code(), "bad_refresh");
    assert_eq!(
        ControlRefusal::Unavailable.code(),
        "control_identity_unavailable"
    );
    assert_eq!(
        ControlRefusal::Refused("workspace_denied").code(),
        "workspace_denied"
    );
}

#[test]
fn unavailable_identity_refuses_exchange_and_refresh_closed() {
    use summrise_control::identity::ControlIdentity;
    let identity = UnavailableIdentity;
    let holder = "ab".repeat(32);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let exchange = rt.block_on(identity.exchange(&holder, ExchangeCredential::Code("code")));
    assert_eq!(
        exchange,
        Err(ControlRefusal::Refused("control_identity_unavailable"))
    );
    assert_eq!(
        exchange.unwrap_err().code(),
        ControlRefusal::Unavailable.code()
    );
    let refresh = rt.block_on(identity.refresh(&holder, "refresh", false, None));
    assert_eq!(
        refresh,
        Err(ControlRefusal::Refused("control_identity_unavailable"))
    );
}

// ---------------------------------------------------------------------------------------------
// The control role's refresh custody (`<control>/refresh.json`, hash-only, 0600, atomic).
// ---------------------------------------------------------------------------------------------

#[test]
fn refresh_custody_stores_hashes_only_privately_without_a_backup() {
    let dir = TempDir::new("refresh-file");
    let custody = RefreshCustody::open(dir.path()).expect("an empty custody");
    let refresh = RefreshCustody::new_refresh();
    assert_eq!(refresh.len(), 64);
    assert!(
        refresh
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        "64 lowercase hex: {refresh}"
    );
    let row = custody
        .issue(
            &refresh,
            &"11".repeat(16),
            &"07".repeat(16),
            Role::Admin,
            NOW,
        )
        .expect("the row issues");
    assert_eq!(row.refresh_hash, RefreshCustody::hash_refresh(&refresh));
    assert_eq!(row.expires_at_ms, NOW + REFRESH_LIFETIME_MS);
    assert_eq!(row.created_at_ms, NOW);

    let path = dir.path().join(REFRESH_FILE);
    let text = std::fs::read_to_string(&path).expect("refresh.json");
    assert!(
        !text.contains(&refresh),
        "the plaintext refresh leaked: {text}"
    );
    assert!(text.contains("control.refresh.v1"), "{text}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "refresh.json must be private");
    }
    assert!(
        !dir.path().join("refresh.json.bak").exists(),
        "no backup may hold a rotated or revoked refresh hash"
    );
    let names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec![REFRESH_FILE.to_owned()], "no temp leftover");

    // A second open over the same directory sees the persisted row: the file is the authority.
    let reopened = RefreshCustody::open(dir.path()).expect("the custody reopens");
    assert_eq!(reopened.lookup(&refresh, NOW + 1), Ok(row));
}

#[test]
fn refresh_custody_prunes_expired_rows_and_caps_at_256_oldest_evicted() {
    let dir = TempDir::new("refresh-cap");
    let custody = RefreshCustody::open(dir.path()).expect("an empty custody");
    let workspace = "07".repeat(16);
    for index in 0..300u64 {
        let refresh = RefreshCustody::new_refresh();
        custody
            .issue(
                &refresh,
                &"00".repeat(16),
                &workspace,
                Role::Admin,
                NOW + index,
            )
            .expect("the row issues");
    }
    let rows = custody.rows().expect("the rows read");
    assert_eq!(rows.len(), MAX_REFRESH_ROWS, "capped at 256");
    assert_eq!(
        rows.first().map(|row| row.created_at_ms),
        Some(NOW + 44),
        "the oldest 44 are evicted"
    );
    assert_eq!(
        rows.last().map(|row| row.created_at_ms),
        Some(NOW + 299),
        "the newest row survives"
    );

    // Expiry boundary: a row is dead at `expires_at_ms == now`, and lookup prunes it.
    let expiring = RefreshCustody::new_refresh();
    custody
        .issue(
            &expiring,
            &"00".repeat(16),
            &workspace,
            Role::Admin,
            NOW + 400,
        )
        .expect("the row issues");
    assert_eq!(
        custody.lookup(&expiring, NOW + 400 + REFRESH_LIFETIME_MS),
        Err(RefreshError::Unknown),
        "a row at its expiry instant is dead"
    );
    assert!(
        custody
            .rows()
            .unwrap()
            .iter()
            .all(|row| row.refresh_hash != RefreshCustody::hash_refresh(&expiring)),
        "the expired row is pruned from disk"
    );

    // Rotation replaces the hash in one row, preserves the session window, and kills the old one.
    let old = RefreshCustody::new_refresh();
    custody
        .issue(
            &old,
            &"00".repeat(16),
            &workspace,
            Role::Operator,
            NOW + 500,
        )
        .expect("the row issues");
    let before = custody.lookup(&old, NOW + 501).expect("the row is live");
    let next = RefreshCustody::new_refresh();
    let rotated = custody.rotate(&old, &next, NOW + 502).expect("rotates");
    assert_eq!(rotated, before);
    assert_eq!(
        custody.lookup(&old, NOW + 503),
        Err(RefreshError::Unknown),
        "the old hash is spent immediately"
    );
    let after = custody
        .lookup(&next, NOW + 503)
        .expect("the new hash is live");
    assert_eq!(after.expires_at_ms, before.expires_at_ms);
    assert_eq!(after.created_at_ms, before.created_at_ms);
    assert_eq!(after.role, Role::Operator);
    assert_eq!(after.principal_id, before.principal_id);

    // Revoke removes the row; a second revoke is closed.
    assert_eq!(custody.revoke(&next, NOW + 504), Ok(after.clone()));
    assert_eq!(custody.lookup(&next, NOW + 505), Err(RefreshError::Unknown));
    assert_eq!(custody.revoke(&next, NOW + 505), Err(RefreshError::Unknown));
}

#[test]
fn a_corrupt_or_wrong_schema_refresh_file_is_refused_at_open() {
    let dir = TempDir::new("refresh-corrupt");
    let path = dir.path().join(REFRESH_FILE);
    std::fs::write(&path, b"not-json").unwrap();
    assert_eq!(
        RefreshCustody::open(dir.path()).err(),
        Some(RefreshError::Storage)
    );
    std::fs::write(&path, br#"{"schema":"control.refresh.v0","rows":[]}"#).unwrap();
    assert_eq!(
        RefreshCustody::open(dir.path()).err(),
        Some(RefreshError::Storage)
    );
}

#[test]
fn rotate_prunes_expired_rows_even_when_the_presented_hash_is_unknown() {
    let dir = TempDir::new("refresh-rotate-prune");
    let custody = RefreshCustody::open(dir.path()).expect("an empty custody");
    let workspace = "07".repeat(16);
    let doomed = RefreshCustody::new_refresh();
    custody
        .issue(&doomed, &"00".repeat(16), &workspace, Role::Admin, NOW)
        .expect("the row issues");
    let next = RefreshCustody::new_refresh();
    let expired_at = NOW + REFRESH_LIFETIME_MS;
    assert_eq!(
        custody.rotate(&"11".repeat(32), &next, expired_at),
        Err(RefreshError::Unknown),
        "an unknown credential is still closed bad_refresh"
    );
    assert!(
        custody.rows().expect("the rows read").is_empty(),
        "rotate persisted the expired-row prune before answering Unknown"
    );

    // The same holds when the presented credential names the expired row itself.
    let stale = RefreshCustody::new_refresh();
    custody
        .issue(
            &stale,
            &"00".repeat(16),
            &workspace,
            Role::Admin,
            expired_at,
        )
        .expect("the second row issues");
    let later = expired_at + REFRESH_LIFETIME_MS;
    assert_eq!(
        custody.rotate(&stale, &next, later),
        Err(RefreshError::Unknown)
    );
    assert!(
        custody.rows().expect("the rows read").is_empty(),
        "rotate of an expired credential persisted the prune"
    );
}

#[cfg(unix)]
#[test]
fn a_non_private_refresh_file_is_refused_on_open_and_read() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = TempDir::new("refresh-mode");
    let custody = RefreshCustody::open(dir.path()).expect("an empty custody");
    let refresh = RefreshCustody::new_refresh();
    custody
        .issue(
            &refresh,
            &"00".repeat(16),
            &"07".repeat(16),
            Role::Admin,
            NOW,
        )
        .expect("the row issues");
    let path = dir.path().join(REFRESH_FILE);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        RefreshCustody::open(dir.path()).err(),
        Some(RefreshError::Storage),
        "a group/other-readable refresh.json is refused at open"
    );
    assert_eq!(
        custody.rows().err(),
        Some(RefreshError::Storage),
        "a later read refuses it too"
    );
    // Restoring 0600 reads the same rows again: the refusal changed nothing on disk.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(custody.rows().expect("the rows read").len(), 1);
}

#[test]
fn the_mint_login_code_helper_writes_the_same_control_custody_file() {
    let dir = TempDir::new("login-helper");
    let workspace = WorkspaceId::mint();
    let minted = mint_login_code(dir.path(), &workspace, NOW, 120_000).expect("mint");
    assert_eq!(minted.expires_at_ms, NOW + 120_000);
    assert!(dir.path().join(LOGIN_CODE_FILE).is_file());
    assert!(LoginCodeCustody::new(dir.path())
        .spend(&minted.code, &workspace, NOW + 1)
        .is_ok());
}

// ---------------------------------------------------------------------------------------------
// The live identity over the opened control role: exchange / refresh / revoke.
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn an_operator_token_exchanges_for_an_owner_assertion_and_a_hashed_refresh_row() {
    let fixture = Fixture::new("identity-token", None).await;
    let token = operator_token();
    write_operator_token(&fixture, &token);
    let identity = identity(&fixture);
    let holder = holder();

    let credential = identity
        .exchange(&holder, ExchangeCredential::Token(&token))
        .await
        .expect("the operator token exchanges");
    assert_eq!(credential.role, Role::Admin);
    assert_eq!(credential.principal_id, "00".repeat(16));
    assert_eq!(credential.workspace, fixture.workspace_id.as_hex());
    assert_eq!(credential.epoch, 1);
    assert_eq!(
        credential.expires_at_ms,
        NOW + 5 * 60 * 1000,
        "the default assertion lifetime (five minutes)"
    );
    assert_eq!(credential.refresh.len(), 64);

    // Offline: the assertion verifies under the epoch subkey chained to the fixture root.
    let envelope = verify_credential(&fixture, &credential);
    assert_eq!(envelope.assertion.holder, holder);
    assert_eq!(envelope.assertion.role, ClaimRole::Admin);
    assert_eq!(envelope.assertion.principal, "00".repeat(16));
    assert_eq!(envelope.assertion.workspace, fixture.workspace_id.as_hex());
    assert_eq!(envelope.assertion.grant_epoch, 1);
    assert_eq!(envelope.assertion.audience, Audience::Workspace);
    assert_eq!(envelope.assertion.expires_at_ms, credential.expires_at_ms);

    // Custody: one hash-only row; the plaintext refresh is never persisted.
    let rows = refresh_rows(&fixture);
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(
        row.refresh_hash,
        RefreshCustody::hash_refresh(&credential.refresh)
    );
    assert_eq!(row.principal_id, "00".repeat(16));
    assert_eq!(row.workspace, fixture.workspace_id.as_hex());
    assert_eq!(row.role, Role::Admin);
    assert_eq!(row.expires_at_ms, NOW + REFRESH_LIFETIME_MS);
    assert_eq!(row.created_at_ms, NOW);
    let text =
        std::fs::read_to_string(fixture.control_dir().join(REFRESH_FILE)).expect("refresh.json");
    assert!(
        !text.contains(&credential.refresh),
        "plaintext refresh leaked"
    );
    assert!(!fixture.control_dir().join("refresh.json.bak").exists());
    assert!(!fixture.control_dir().join("refresh.json.tmp").exists());
}

#[tokio::test]
async fn wrong_or_malformed_operator_tokens_are_refused_with_no_refresh_row() {
    let fixture = Fixture::new("identity-bad-token", None).await;
    let token = operator_token();
    write_operator_token(&fixture, &token);
    let identity = identity(&fixture);
    let holder = holder();

    for wrong in ["00".repeat(32), "not-hex".to_owned(), "ab".repeat(31)] {
        assert_eq!(
            identity
                .exchange(&holder, ExchangeCredential::Token(&wrong))
                .await,
            Err(ControlRefusal::BadCredential),
            "wrong token {wrong}"
        );
    }
    assert!(
        !fixture.control_dir().join(REFRESH_FILE).exists(),
        "a refusal writes no refresh row at all"
    );

    // No operator token file: the same closed refusal, not an availability leak.
    std::fs::remove_file(&fixture.cfg.operator_token_file).expect("the token file is removed");
    assert_eq!(
        identity
            .exchange(&holder, ExchangeCredential::Token(&token))
            .await,
        Err(ControlRefusal::BadCredential)
    );

    // A token file another local account can read is a config fault, still the closed answer.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        write_operator_token(&fixture, &token);
        std::fs::set_permissions(
            &fixture.cfg.operator_token_file,
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        assert_eq!(
            identity
                .exchange(&holder, ExchangeCredential::Token(&token))
                .await,
            Err(ControlRefusal::BadCredential)
        );
        assert!(!fixture.control_dir().join(REFRESH_FILE).exists());
    }
}

#[tokio::test]
async fn a_login_code_exchanges_once_for_an_owner_assertion_and_a_second_spend_is_refused() {
    let fixture = Fixture::new("identity-code", None).await;
    let identity = identity(&fixture);
    let holder = holder();
    let minted = identity.mint_login_code(NOW).expect("a login code mints");
    assert_eq!(minted.code.len(), 64);
    assert_eq!(minted.expires_at_ms, NOW + LOGIN_CODE_TTL_MS);
    assert_eq!(LOGIN_CODE_TTL_MS, 120_000);

    let path = fixture.control_dir().join(LOGIN_CODE_FILE);
    let text = std::fs::read_to_string(&path).expect("login.code");
    assert!(
        !text.contains(&minted.code),
        "plaintext login code leaked: {text}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    assert!(
        !fixture.control_dir().join("login.code.bak").exists()
            && !fixture.control_dir().join("login.json.bak").exists(),
        "no backup copy of the code"
    );

    let credential = identity
        .exchange(&holder, ExchangeCredential::Code(&minted.code))
        .await
        .expect("the login code exchanges");
    assert_eq!(credential.role, Role::Admin);
    assert_eq!(credential.principal_id, "00".repeat(16));
    assert_eq!(credential.workspace, fixture.workspace_id.as_hex());
    verify_credential(&fixture, &credential);
    assert!(!path.exists(), "a spent code is removed");
    assert_eq!(refresh_rows(&fixture).len(), 1);

    // Replay: the spent code is gone and no second refresh row appears.
    assert_eq!(
        identity
            .exchange(&holder, ExchangeCredential::Code(&minted.code))
            .await,
        Err(ControlRefusal::BadCredential)
    );
    assert_eq!(refresh_rows(&fixture).len(), 1, "a replay mints nothing");
    // A missing code is the same closed refusal.
    assert_eq!(
        identity
            .exchange(&holder, ExchangeCredential::Code(&"00".repeat(32)))
            .await,
        Err(ControlRefusal::BadCredential)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_concurrent_login_code_spends_yield_exactly_one_owner_credential() {
    let fixture = Fixture::new("identity-code-race", None).await;
    let identity = Arc::new(identity(&fixture));
    let holder = holder();
    let minted = identity.mint_login_code(NOW).expect("a login code mints");
    let gate = Arc::new(tokio::sync::Barrier::new(2));
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let identity = Arc::clone(&identity);
        let holder = holder.clone();
        let code = minted.code.clone();
        let gate = Arc::clone(&gate);
        tasks.push(tokio::spawn(async move {
            gate.wait().await;
            identity
                .exchange(&holder, ExchangeCredential::Code(&code))
                .await
        }));
    }
    let mut winners = Vec::new();
    let mut refused = 0;
    for task in tasks {
        match task.await.expect("the task joins") {
            Ok(credential) => winners.push(credential),
            Err(ControlRefusal::BadCredential) => refused += 1,
            Err(other) => panic!("unexpected refusal: {other:?}"),
        }
    }
    assert_eq!(winners.len(), 1, "exactly one concurrent spend wins");
    assert_eq!(refused, 1, "the loser is closed bad_credential");
    assert!(
        !fixture.control_dir().join(LOGIN_CODE_FILE).exists(),
        "the spent code is removed"
    );
    let rows = refresh_rows(&fixture);
    assert_eq!(rows.len(), 1, "one exchange mints one refresh row");
    assert_eq!(
        rows[0].refresh_hash,
        RefreshCustody::hash_refresh(&winners[0].refresh)
    );
    assert_eq!(winners[0].role, Role::Admin);
    assert_eq!(winners[0].principal_id, "00".repeat(16));
    verify_credential(&fixture, &winners[0]);
}

#[tokio::test]
async fn a_wrong_login_code_does_not_burn_the_waiting_code() {
    let fixture = Fixture::new("identity-code-wrong", None).await;
    let identity = identity(&fixture);
    let holder = holder();
    let minted = identity.mint_login_code(NOW).expect("a login code mints");
    let path = fixture.control_dir().join(LOGIN_CODE_FILE);

    assert_eq!(
        identity
            .exchange(&holder, ExchangeCredential::Code(&"00".repeat(32)))
            .await,
        Err(ControlRefusal::BadCredential)
    );
    assert!(
        path.exists(),
        "a wrong code leaves the waiting code in place"
    );
    assert_eq!(refresh_rows(&fixture).len(), 0);

    let credential = identity
        .exchange(&holder, ExchangeCredential::Code(&minted.code))
        .await
        .expect("the real code still spends");
    assert_eq!(credential.role, Role::Admin);
    assert!(!path.exists());
}

#[tokio::test]
async fn an_expired_or_foreign_login_code_is_refused_and_cleaned_up() {
    let fixture = Fixture::new("identity-code-expiry", None).await;
    let identity = identity(&fixture);
    let holder = holder();
    let path = fixture.control_dir().join(LOGIN_CODE_FILE);

    // Expired: two minutes after mint the code is dead and the file is removed.
    let minted = identity.mint_login_code(NOW).expect("a login code mints");
    fixture.clock.set(NOW + LOGIN_CODE_TTL_MS);
    assert_eq!(
        identity
            .exchange(&holder, ExchangeCredential::Code(&minted.code))
            .await,
        Err(ControlRefusal::BadCredential),
        "the expiry boundary is exclusive"
    );
    assert!(!path.exists(), "an expired code is removed");
    fixture.clock.set(NOW);

    // Foreign workspace: refused without burning the waiting code.
    let foreign = LoginCodeCustody::new(fixture.control_dir())
        .mint(&WorkspaceId::from_seed(9), NOW)
        .expect("a foreign code is written");
    assert_eq!(
        identity
            .exchange(&holder, ExchangeCredential::Code(&foreign.code))
            .await,
        Err(ControlRefusal::BadCredential)
    );
    assert!(
        path.exists(),
        "a foreign-workspace code is left in place, never burned"
    );
    assert!(refresh_rows(&fixture).is_empty());
}

#[tokio::test]
async fn a_member_join_code_is_refused_as_an_exchange_credential_and_never_mints_owner() {
    let fixture = Fixture::new("identity-join", None).await;
    let identity = identity(&fixture);
    let holder = holder();
    let join = fixture
        .role
        .joins
        .lock()
        .unwrap()
        .issue(NOW, &fixture.workspace_id, Role::Member)
        .expect("a member join code issues")
        .0;
    assert_eq!(join.len(), 64);

    assert_eq!(
        identity
            .exchange(&holder, ExchangeCredential::Code(&join))
            .await,
        Err(ControlRefusal::BadCredential),
        "Q1: a join code is not an exchange credential"
    );
    assert!(
        !fixture.control_dir().join(REFRESH_FILE).exists(),
        "no refresh row is written for a refused join code"
    );
    assert!(!fixture.control_dir().join(LOGIN_CODE_FILE).exists());
    // The join code itself is untouched: redemption is a retired flow (C5c-5), not an exchange.
    let role = fixture
        .role
        .joins
        .lock()
        .unwrap()
        .redeem(&join, NOW, &fixture.workspace_id)
        .expect("the join code is still unspent");
    assert_eq!(role, Role::Member);
}

#[tokio::test]
async fn exchange_refresh_rotates_once_and_the_old_refresh_dies() {
    let fixture = Fixture::new("identity-rotate", None).await;
    let token = operator_token();
    write_operator_token(&fixture, &token);
    let identity = identity(&fixture);
    let holder = holder();
    let first = identity
        .exchange(&holder, ExchangeCredential::Token(&token))
        .await
        .expect("the exchange");
    let first_row = refresh_rows(&fixture).remove(0);

    let second = match identity
        .refresh(&holder, &first.refresh, false, None)
        .await
        .expect("the refresh rotates")
    {
        RefreshReply::Credential(credential) => credential,
        RefreshReply::Revoked => panic!("a rotation must not answer revoked"),
    };
    assert_ne!(second.refresh, first.refresh);
    assert_eq!(second.principal_id, "00".repeat(16));
    assert_eq!(second.role, Role::Admin);
    assert_eq!(second.workspace, fixture.workspace_id.as_hex());
    assert_eq!(second.epoch, 1);
    let envelope = verify_credential(&fixture, &second);
    assert_eq!(envelope.assertion.holder, holder);
    assert_eq!(envelope.assertion.role, ClaimRole::Admin);
    assert_eq!(envelope.assertion.expires_at_ms, second.expires_at_ms);

    // One row remains, holding the new hash and the original session window.
    let rows = refresh_rows(&fixture);
    assert_eq!(rows.len(), 1, "rotation replaces the row, one hash only");
    assert_eq!(
        rows[0].refresh_hash,
        RefreshCustody::hash_refresh(&second.refresh)
    );
    assert_eq!(rows[0].created_at_ms, first_row.created_at_ms);
    assert_eq!(
        rows[0].expires_at_ms, first_row.expires_at_ms,
        "rotation preserves the session window"
    );
    assert_eq!(
        identity.refresh(&holder, &first.refresh, false, None).await,
        Err(ControlRefusal::BadRefresh),
        "the old refresh dies immediately: no grace in the control store"
    );

    // And the rotated credential keeps rotating.
    let third = match identity
        .refresh(&holder, &second.refresh, false, None)
        .await
        .expect("the rotated refresh works")
    {
        RefreshReply::Credential(credential) => credential,
        RefreshReply::Revoked => panic!("a rotation must not answer revoked"),
    };
    assert_ne!(third.refresh, second.refresh);
    assert_eq!(
        refresh_rows(&fixture)[0].refresh_hash,
        RefreshCustody::hash_refresh(&third.refresh)
    );
}

#[tokio::test]
async fn a_refresh_near_the_rows_expiry_caps_the_assertion_at_the_row_expiry() {
    let fixture = Fixture::new("identity-refresh-near-expiry", None).await;
    let identity = identity(&fixture);
    let holder = holder();
    let refresh = RefreshCustody::new_refresh();
    let window_ms = 60_000;
    let row = RefreshCustody::open(fixture.control_dir())
        .expect("the custody opens")
        .issue(
            &refresh,
            &"00".repeat(16),
            &fixture.workspace_id.as_hex(),
            Role::Admin,
            NOW - REFRESH_LIFETIME_MS + window_ms,
        )
        .expect("a near-expiry row issues");
    assert_eq!(row.expires_at_ms, NOW + window_ms);
    assert!(
        row.expires_at_ms < NOW + 5 * 60 * 1000,
        "the row expires before the default five-minute assertion lifetime"
    );

    let credential = match identity
        .refresh(&holder, &refresh, false, None)
        .await
        .expect("a live row refreshes before the row expires")
    {
        RefreshReply::Credential(credential) => credential,
        RefreshReply::Revoked => panic!("a rotation must not answer revoked"),
    };
    assert_eq!(
        credential.expires_at_ms, row.expires_at_ms,
        "the assertion is capped at the row's expiry, not now + five minutes"
    );
    let envelope = verify_credential(&fixture, &credential);
    assert_eq!(
        envelope.assertion.expires_at_ms, row.expires_at_ms,
        "the signed claim carries the same cap"
    );
    let rows = refresh_rows(&fixture);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].expires_at_ms, row.expires_at_ms,
        "rotation preserves the near-expiry window"
    );

    // At the row's expiry the rotated credential is dead and the row is pruned.
    fixture.clock.set(row.expires_at_ms);
    assert_eq!(
        identity
            .refresh(&holder, &credential.refresh, false, None)
            .await,
        Err(ControlRefusal::BadRefresh)
    );
    assert!(refresh_rows(&fixture).is_empty());
}

#[tokio::test]
async fn refresh_refuses_unknown_expired_and_revoked_credentials() {
    let fixture = Fixture::new("identity-refresh-refuse", None).await;
    let token = operator_token();
    write_operator_token(&fixture, &token);
    let identity = identity(&fixture);
    let holder = holder();

    // Unknown and malformed credentials: the same closed `bad_refresh`.
    for presented in ["00".repeat(32), "not-a-refresh".to_owned(), String::new()] {
        assert_eq!(
            identity.refresh(&holder, &presented, false, None).await,
            Err(ControlRefusal::BadRefresh),
            "credential {presented:?}"
        );
    }

    // Expired: the row is pruned and the credential dies.
    let issued = identity
        .exchange(&holder, ExchangeCredential::Token(&token))
        .await
        .expect("the exchange");
    fixture.clock.set(NOW + REFRESH_LIFETIME_MS);
    assert_eq!(
        identity
            .refresh(&holder, &issued.refresh, false, None)
            .await,
        Err(ControlRefusal::BadRefresh),
        "the refresh dies at its expiry instant"
    );
    assert!(
        refresh_rows(&fixture).is_empty(),
        "the expired row is pruned from disk"
    );
    fixture.clock.set(NOW);

    // Revoke: removes the row and answers `revoked: true`; re-use and re-revoke are closed.
    let live = identity
        .exchange(&holder, ExchangeCredential::Token(&token))
        .await
        .expect("the exchange");
    assert_eq!(
        identity
            .refresh(&holder, &live.refresh, true, Some(&live.assertion))
            .await,
        Ok(RefreshReply::Revoked)
    );
    assert!(refresh_rows(&fixture).is_empty(), "revoke removes the row");
    assert_eq!(
        identity.refresh(&holder, &live.refresh, false, None).await,
        Err(ControlRefusal::BadRefresh)
    );
    assert_eq!(
        identity.refresh(&holder, &live.refresh, true, None).await,
        Err(ControlRefusal::BadRefresh),
        "revoking a spent refresh is closed, not silently ok"
    );

    // A rotation with an assertion supplied still uses the row, not the assertion, as authority.
    let next = identity
        .exchange(&holder, ExchangeCredential::Token(&token))
        .await
        .expect("the exchange");
    assert!(matches!(
        identity
            .refresh(&holder, &next.refresh, false, Some("not-an-assertion"))
            .await,
        Ok(RefreshReply::Credential(_))
    ));
}

#[tokio::test]
async fn a_refresh_row_mints_its_own_role_and_principal_and_never_escalates_a_member() {
    let fixture = Fixture::new("identity-member", None).await;
    let identity = identity(&fixture);
    let holder = holder();
    let member_refresh = RefreshCustody::new_refresh();
    let member_id = hex::encode(&[0x77u8; 16]);
    assert_ne!(member_id, "00".repeat(16));
    let row = RefreshCustody::open(fixture.control_dir())
        .expect("the custody opens")
        .issue(
            &member_refresh,
            &member_id,
            &fixture.workspace_id.as_hex(),
            Role::Member,
            NOW,
        )
        .expect("a member row issues");
    assert_eq!(row.role, Role::Member);

    let credential = match identity
        .refresh(&holder, &member_refresh, false, None)
        .await
        .expect("a member row refreshes")
    {
        RefreshReply::Credential(credential) => credential,
        RefreshReply::Revoked => panic!("a rotation must not answer revoked"),
    };
    assert_eq!(credential.role, Role::Member, "a member never mints admin");
    assert_eq!(
        credential.principal_id, member_id,
        "a member never mints the owner principal"
    );
    let envelope = verify_credential(&fixture, &credential);
    assert_eq!(envelope.assertion.role, ClaimRole::Member);
    assert_eq!(envelope.assertion.principal, member_id);
    assert_eq!(envelope.assertion.holder, holder);

    // The rotated member refresh stays a member refresh: nothing escalates on rotation.
    let rotated = match identity
        .refresh(&holder, &credential.refresh, false, None)
        .await
        .expect("the rotated member refresh works")
    {
        RefreshReply::Credential(credential) => credential,
        RefreshReply::Revoked => panic!("a rotation must not answer revoked"),
    };
    assert_eq!(rotated.role, Role::Member);
    assert_eq!(rotated.principal_id, member_id);
}

#[tokio::test]
async fn a_refresh_row_for_another_workspace_is_refused_and_never_mints_across_workspaces() {
    let fixture = Fixture::new("identity-foreign-row", None).await;
    let identity = identity(&fixture);
    let holder = holder();
    let foreign_refresh = RefreshCustody::new_refresh();
    let foreign_workspace = "99".repeat(16);
    RefreshCustody::open(fixture.control_dir())
        .expect("the custody opens")
        .issue(
            &foreign_refresh,
            &"11".repeat(16),
            &foreign_workspace,
            Role::Admin,
            NOW,
        )
        .expect("a foreign row issues");

    assert_eq!(
        identity
            .refresh(&holder, &foreign_refresh, false, None)
            .await,
        Err(ControlRefusal::BadRefresh),
        "a refresh row from another workspace mints nothing"
    );
    assert_eq!(
        identity
            .refresh(&holder, &foreign_refresh, true, None)
            .await,
        Err(ControlRefusal::BadRefresh)
    );
    // The refusal neither rotated nor revoked the foreign row.
    let rows = refresh_rows(&fixture);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].workspace, foreign_workspace);
    assert_eq!(
        rows[0].refresh_hash,
        RefreshCustody::hash_refresh(&foreign_refresh)
    );
}

#[tokio::test]
async fn concurrent_refreshes_of_one_credential_rotate_exactly_once() {
    let fixture = Fixture::new("identity-concurrent", None).await;
    let token = operator_token();
    write_operator_token(&fixture, &token);
    let identity = Arc::new(identity(&fixture));
    let holder = holder();
    let issued = identity
        .exchange(&holder, ExchangeCredential::Token(&token))
        .await
        .expect("the exchange");

    let mut tasks = Vec::new();
    for _ in 0..8 {
        let identity = Arc::clone(&identity);
        let holder = holder.clone();
        let refresh = issued.refresh.clone();
        tasks.push(tokio::spawn(async move {
            identity.refresh(&holder, &refresh, false, None).await
        }));
    }
    let mut winners = Vec::new();
    let mut refused = 0;
    for task in tasks {
        match task.await.expect("the task joins") {
            Ok(RefreshReply::Credential(credential)) => winners.push(credential),
            Ok(RefreshReply::Revoked) => panic!("a refresh must not revoke"),
            Err(ControlRefusal::BadRefresh) => refused += 1,
            Err(other) => panic!("unexpected refusal: {other:?}"),
        }
    }
    assert_eq!(winners.len(), 1, "exactly one rotation wins the race");
    assert_eq!(refused, 7, "every loser is closed `bad_refresh`");
    let rows = refresh_rows(&fixture);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].refresh_hash,
        RefreshCustody::hash_refresh(&winners[0].refresh)
    );
    // The write stayed whole: the file parses and the winner's credential rotates again.
    let next = match identity
        .refresh(&holder, &winners[0].refresh, false, None)
        .await
        .expect("the winner's refresh works")
    {
        RefreshReply::Credential(credential) => credential,
        RefreshReply::Revoked => panic!("a rotation must not answer revoked"),
    };
    assert_ne!(next.refresh, winners[0].refresh);
}

#[tokio::test]
async fn the_refresh_credential_survives_a_reopened_identity_and_a_corrupt_store_refuses_open() {
    let fixture = Fixture::new("identity-restart", None).await;
    let token = operator_token();
    write_operator_token(&fixture, &token);
    let holder = holder();
    let issued = {
        let identity = identity(&fixture);
        identity
            .exchange(&holder, ExchangeCredential::Token(&token))
            .await
            .expect("the exchange")
    }; // this identity is dropped; the next one re-reads `<control>/refresh.json`

    let reopened = identity(&fixture);
    let rotated = match reopened
        .refresh(&holder, &issued.refresh, false, None)
        .await
        .expect("the persisted refresh still rotates")
    {
        RefreshReply::Credential(credential) => credential,
        RefreshReply::Revoked => panic!("a rotation must not answer revoked"),
    };
    assert_ne!(rotated.refresh, issued.refresh);

    // A corrupt refresh store refuses the identity open rather than silently resetting.
    std::fs::write(fixture.control_dir().join(REFRESH_FILE), b"not-json").expect("corrupt");
    let error = Identity::open_with_clock(
        Arc::clone(&fixture.role),
        fixture.clock.clone() as Arc<dyn summrise_control::serve::Clock>,
    )
    .expect_err("a corrupt refresh store refuses");
    assert!(
        matches!(error, IdentityError::RefreshStore { .. }),
        "{error:?}"
    );
    assert!(error.to_string().contains("refresh.json"), "{error}");
}

#[tokio::test]
async fn the_token_store_schema_is_untouched_and_an_existing_srm_token_keeps_working() {
    let fixture = Fixture::new("identity-token-store", None).await;
    let (_, token) = fixture.create_token(
        "ops",
        TokenScope::Device(fixture.device_a.clone()),
        &["state.get"],
        Some(1),
        Some(Role::Operator),
        None,
    );
    let tokens_path = fixture.control_dir().join("tokens.json");
    let before = std::fs::read(&tokens_path).expect("tokens.json");
    let facts_before = summrise_control::token::authenticate_token(&fixture.state, &token, NOW)
        .expect("the srm_ token authenticates before C5c-1");
    assert_eq!(facts_before.workspace_hex, fixture.workspace_id.as_hex());

    let operator = operator_token();
    write_operator_token(&fixture, &operator);
    let identity = identity(&fixture);
    let holder = holder();
    let credential = identity
        .exchange(&holder, ExchangeCredential::Token(&operator))
        .await
        .expect("the operator exchanges");
    let _ = identity
        .refresh(&holder, &credential.refresh, false, None)
        .await
        .expect("the refresh rotates");

    assert_eq!(
        std::fs::read(&tokens_path).expect("tokens.json"),
        before,
        "C5c-1 never rewrites the token store"
    );
    let facts_after = summrise_control::token::authenticate_token(&fixture.state, &token, NOW)
        .expect("the existing srm_ token still authenticates");
    assert_eq!(facts_after, facts_before);
    // The refresh custody is a separate file beside it, never a new token-store field.
    assert!(fixture.control_dir().join(REFRESH_FILE).is_file());
    assert!(
        !before
            .windows(REFRESH_FILE.len())
            .any(|window| window == REFRESH_FILE.as_bytes()),
        "the token store schema names no refresh file"
    );
}
