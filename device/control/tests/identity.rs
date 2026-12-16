//! The identity custody seam (`summrise_control::identity`): login-code custody (hash-only,
//! two-minute default TTL, spend-once), operator token loading/verification, and the wire
//! shapes the hub entry exchanges with the control role.

mod common;

use common::*;
use summrise_control::config::LOGIN_CODE_TTL_MS;
use summrise_control::identity::{
    load_operator_token, verify_operator_token, ControlRefusal, EntryCredential,
    ExchangeCredential, LoginCodeCustody, LoginCodeError, OperatorTokenError, RefreshReply,
    UnavailableIdentity, DEFAULT_LOGIN_CODE_TTL_MS, LOGIN_CODE_FILE,
};
use summrise_control::workspace::{Role, WorkspaceId};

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
