//! Operator sessions.
//!
//! The operator presents one secret, once: the 32-byte token from `--operator-token-file`. The
//! console answers with a session token it generates and expires after thirty days.
//!
//! The session outlives a console restart: `<data>/sessions.json` holds each session's token HASH,
//! CSRF value and expiry, so a deploy does not sign the operator out (measured: every restart used
//! to, and a day of deploys meant a day of sign-ins). The token itself is never written, which still
//! means a copy of the file is not a credential. Both comparisons — the secret and the session —
//! walk the full 32 bytes, so neither tells a caller how many leading bytes it guessed.

use std::path::Path;

use axum::http::{header, HeaderMap};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

use crate::hex;
use crate::workspace::{PrincipalId, Role, Workspace, WorkspaceId};

/// How long a session token is valid.
///
/// Thirty days, not one: the console is a single operator's page behind Cloudflare Access, and a
/// day-long session meant signing in again every morning — the one thing an operator asked about
/// twice. The session is a hash on disk, `HttpOnly`, `SameSite=Lax`, and `Secure` whenever the
/// request arrived over TLS, so the longer life widens nothing an attacker could not already reach
/// with the operator token itself.
pub(crate) const SESSION_LIFETIME_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// One operator session. The token is not kept — only its hash — so a restart can validate a cookie
/// without the file being a credential.
#[derive(Clone, Debug)]
pub(crate) struct Session {
    /// SHA-256 of the token the caller presents, in bytes.
    pub(crate) token_hash: [u8; 32],
    /// When the session stops being valid, in Unix milliseconds.
    pub(crate) expires_at_ms: u64,
    /// The value a server-rendered form echoes back. It lives in the session (server memory),
    /// never in the cookie, so a cross-site request cannot read it.
    pub(crate) csrf: [u8; 32],
    /// The workspace this session was minted for. A cookie from another workspace is not a
    /// credential here, even though its hash and csrf are well formed.
    pub(crate) workspace: WorkspaceId,
    /// The role this session acts with in that workspace. A session is a principal, so the role
    /// travels with it; the routes that need more than authentication ask this field.
    pub(crate) role: Role,
    /// The member this session is. Absent on a row written before P3, which reads as the owner.
    pub(crate) principal: PrincipalId,
}

/// A fresh session token from the OS CSPRNG.
pub(crate) fn new_session_token() -> [u8; 32] {
    random_32()
}

/// 32 bytes from the OS CSPRNG, for every secret this service mints: a session token, an
/// enrollment code, a device token.
pub(crate) fn random_32() -> [u8; 32] {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes
}

/// The bearer token from the request headers, decoded to its 32 bytes.
pub(crate) fn bearer_secret(headers: &HeaderMap) -> Option<[u8; 32]> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    hex::decode_32(value.strip_prefix("Bearer ")?)
}

/// Whether two byte strings are equal without returning early on the first difference.
pub(crate) fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }

    let mut difference = 0u8;
    for (left, right) in left.iter().zip(right.iter()) {
        difference |= left ^ right;
    }

    difference == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{Role, Workspace};
    use serde_json::{json, Value};
    use std::fs;
    use std::path::PathBuf;

    fn tempdir(tag: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("summrise-auth-{}-{}", std::process::id(), tag));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir");
        path
    }

    fn write_rows(data: &Path, rows: &[Value]) {
        fs::write(
            sessions_path(data),
            serde_json::to_vec(rows).expect("rows serialize"),
        )
        .expect("sessions file");
    }

    #[test]
    fn equal_secrets_match_and_one_changed_byte_does_not() {
        let secret = [0x5a; 32];
        assert!(constant_time_eq(&secret, &secret));

        let mut other = secret;
        other[31] ^= 0x01;
        assert!(!constant_time_eq(&secret, &other));

        assert!(!constant_time_eq(&secret, &secret[..31]));
        assert!(constant_time_eq(&[], &[]));
    }

    #[test]
    fn two_sessions_are_different_tokens() {
        assert_ne!(new_session_token(), new_session_token());
    }

    /// A token hash comparison must look at every byte, including the last one.
    #[test]
    fn a_token_hash_still_walks_all_32_bytes() {
        use sha2::Digest;

        let hash: [u8; 32] = sha2::Sha256::digest(b"session-token").into();
        let mut last = hash;
        last[31] ^= 0x01;
        let mut first = hash;
        first[0] ^= 0x80;
        assert!(constant_time_eq(&hash, &hash));
        assert!(
            !constant_time_eq(&hash, &last),
            "a flipped last byte is refused"
        );
        assert!(
            !constant_time_eq(&hash, &first),
            "a flipped first byte is refused"
        );
    }

    /// A session file written before sessions had an owner is adopted into the workspace loading
    /// it and rewritten once, with the same 0600/no-backup writer as every credential file.
    #[test]
    fn a_session_without_an_owner_is_migrated_once() {
        let data = tempdir("adopt");
        let local = Workspace::fixture(7);
        let token_hash = [0x11; 32];
        let csrf = [0x22; 32];
        write_rows(
            &data,
            &[json!({
                "token_hash": hex::encode(&token_hash),
                "csrf": hex::encode(&csrf),
                "expires_at_ms": 9_000u64,
            })],
        );

        let sessions = load_sessions_for(&data, 1_000, &local.id);
        assert_eq!(sessions.len(), 1, "a legacy session is not dropped");
        assert_eq!(
            sessions[0].workspace, local.id,
            "it joins the loading workspace"
        );
        assert_eq!(sessions[0].token_hash, token_hash);
        assert_eq!(sessions[0].csrf, csrf);

        let first = fs::read(sessions_path(&data)).expect("the file is rewritten");
        let rewritten: Value = serde_json::from_slice(&first).expect("valid JSON");
        assert_eq!(
            rewritten[0]["workspace"],
            json!(local.id.as_hex()),
            "the adopted owner is persisted once"
        );
        assert!(
            !data.join("sessions.json.bak").exists(),
            "no backup of a session file"
        );

        let second = load_sessions_for(&data, 1_000, &local.id);
        assert_eq!(second.len(), 1, "a second load is stable");
        assert_eq!(second[0].workspace, local.id);
        assert_eq!(
            fs::read(sessions_path(&data)).expect("still readable"),
            first,
            "no second rewrite is needed"
        );
        fs::remove_dir_all(&data).ok();
    }

    /// A session owned by B is invisible to A; a refused load never rewrites B's row away.
    #[test]
    fn a_session_from_b_is_not_reused_by_a() {
        let data = tempdir("cross");
        let a = Workspace::fixture(1);
        let b = Workspace::fixture(2);
        write_rows(
            &data,
            &[
                json!({
                    "token_hash": hex::encode(&[0x33; 32]),
                    "csrf": hex::encode(&[0x44; 32]),
                    "expires_at_ms": 9_000u64,
                    "workspace": b.id.as_hex(),
                }),
                json!({
                    "token_hash": hex::encode(&[0x55; 32]),
                    "csrf": hex::encode(&[0x66; 32]),
                    "expires_at_ms": 9_000u64,
                    "workspace": a.id.as_hex(),
                }),
            ],
        );

        let from_a = load_sessions_for(&data, 1_000, &a.id);
        assert_eq!(from_a.len(), 1, "A sees only its own session");
        assert_eq!(from_a[0].workspace, a.id);
        assert_eq!(from_a[0].token_hash, [0x55; 32]);

        let from_b = load_sessions_for(&data, 1_000, &b.id);
        assert_eq!(from_b.len(), 1, "B sees only its own session");
        assert_eq!(from_b[0].token_hash, [0x33; 32]);

        let raw: Value = serde_json::from_slice(&fs::read(sessions_path(&data)).expect("file"))
            .expect("valid JSON");
        assert_eq!(
            raw.as_array().expect("array").len(),
            2,
            "both rows stay on disk"
        );
        fs::remove_dir_all(&data).ok();
    }

    /// A session row written before roles existed reads as the admin the one session always was,
    /// and a role written now is persisted by its wire name and read back.
    #[test]
    fn a_session_without_a_role_reads_as_admin_and_a_role_round_trips() {
        let data = tempdir("role");
        let local = Workspace::fixture(7);
        write_rows(
            &data,
            &[json!({
                "token_hash": hex::encode(&[0x11; 32]),
                "csrf": hex::encode(&[0x22; 32]),
                "expires_at_ms": 9_000u64,
                "workspace": local.id.as_hex(),
            })],
        );

        let legacy = load_sessions_for(&data, 1_000, &local.id);
        assert_eq!(legacy.len(), 1, "the legacy row is a session");
        assert_eq!(
            legacy[0].role,
            Role::Admin,
            "an absent role is today's admin session, never a downgrade"
        );

        let operator = Session {
            role: Role::Operator,
            ..legacy[0].clone()
        };
        save_sessions(&data, &[operator]).expect("the session is saved");
        let stored: Value =
            serde_json::from_slice(&fs::read(sessions_path(&data)).expect("the session file"))
                .expect("valid JSON");
        assert_eq!(
            stored[0]["role"],
            json!("operator"),
            "the role is persisted by name"
        );
        assert_eq!(
            load_sessions_for(&data, 1_000, &local.id)[0].role,
            Role::Operator,
            "and read back"
        );
        fs::remove_dir_all(&data).ok();
    }

    /// A login code is bound to the workspace that wrote it: A spends it, a replay and B fail.
    #[test]
    fn a_login_code_is_spent_in_its_workspace_only() {
        let data = tempdir("code-owner");
        let a = Workspace::fixture(3);
        let b = Workspace::fixture(4);
        // The issuer records its workspace in workspace.json; a code written from there belongs to A.
        fs::write(
            data.join("workspace.json"),
            json!({ "id": a.id.as_hex(), "name": "fixture" }).to_string(),
        )
        .expect("a fixture workspace on disk");

        let code = crate::store::LoginCode {
            code: "c".repeat(64),
            expires_at_ms: 2_000,
        };
        crate::store::write_login_code(&data, &code).expect("the code is written");
        assert!(
            crate::store::spend_login_code_for(&data, &code.code, 1_000, &a.id).is_ok(),
            "A spends its own code"
        );
        assert!(
            crate::store::spend_login_code_for(&data, &code.code, 1_000, &a.id).is_err(),
            "a replay fails"
        );

        crate::store::write_login_code(&data, &code).expect("a fresh code");
        assert!(
            crate::store::spend_login_code_for(&data, &code.code, 1_000, &b.id).is_err(),
            "B cannot spend A's code"
        );
        assert!(
            data.join("login.code").exists(),
            "a cross-workspace refusal does not burn the code"
        );
        assert!(
            crate::store::spend_login_code_for(&data, &code.code, 1_000, &a.id).is_ok(),
            "and A still can"
        );

        // A code file from before workspaces existed is adopted once, then rewritten with its owner.
        fs::write(
            data.join("login.code"),
            json!({ "code": code.code, "expires_at_ms": 2_000u64 }).to_string(),
        )
        .expect("a legacy code file");
        assert!(
            crate::store::spend_login_code_for(&data, "wrong", 1_000, &a.id).is_err(),
            "a wrong code is refused"
        );
        let stored: Value =
            serde_json::from_slice(&fs::read(data.join("login.code")).expect("file"))
                .expect("JSON");
        assert_eq!(
            stored["workspace"],
            json!(a.id.as_hex()),
            "the legacy code is adopted once"
        );
        assert!(
            crate::store::spend_login_code_for(&data, &code.code, 1_000, &a.id).is_ok(),
            "and then spends"
        );
        fs::remove_dir_all(&data).ok();
    }
}

/// The file a console restart reads sessions back from.
pub(crate) fn sessions_path(data: &Path) -> std::path::PathBuf {
    data.join("sessions.json")
}

/// One session as the file keeps it.
#[derive(Serialize, Deserialize)]
struct StoredSession {
    token_hash: String,
    csrf: String,
    expires_at_ms: u64,
    /// Missing in files written before sessions had owners; adopted at load time.
    #[serde(default)]
    workspace: Option<String>,
    /// Missing in files written before roles existed. The console had exactly one session and it
    /// was the workspace's admin, so an absent role reads as admin: the same rolling-upgrade rule
    /// a token row without a role claim follows, and it never turns an existing session into a
    /// lesser one on upgrade.
    #[serde(default = "legacy_session_role")]
    role: Role,
    /// Missing in files written before principals existed. The one session always was the owner.
    #[serde(default)]
    principal: Option<String>,
}

/// The role of a session row written before roles existed: the admin the one session always was.
fn legacy_session_role() -> Role {
    Role::Admin
}

/// Read the sessions a previous run left for `workspace`, dropping anything malformed, expired or
/// owned by another workspace.
///
/// A row with no owner was written before workspaces existed. It is adopted into `workspace` **at
/// load time**, never from an id cached earlier — `Workspace::local` re-reads `workspace.json` on
/// every call, so a malformed file that was quarantined and re-minted between two loads cannot
/// orphan an earlier adoption. Adoption rewrites the whole file once through the credential writer
/// (0600, no `.bak`), preserving every row including sessions owned by other workspaces: historical
/// data is never silently reclassified or dropped.
pub(crate) fn load_sessions_for(data: &Path, now_ms: u64, workspace: &WorkspaceId) -> Vec<Session> {
    let Ok(text) = std::fs::read_to_string(sessions_path(data)) else {
        return Vec::new();
    };
    let Ok(mut rows) = serde_json::from_str::<Vec<StoredSession>>(&text) else {
        eprintln!("summrise-console: the session file is not readable JSON; starting signed out");
        return Vec::new();
    };

    let own_hex = workspace.as_hex();
    let adopted = rows
        .iter_mut()
        .filter(|row| row.workspace.is_none())
        .map(|row| row.workspace = Some(own_hex.clone()))
        .count();
    if adopted > 0 {
        if let Err(error) = save_stored_sessions(data, &rows) {
            // The in-memory adoption still stands; only the on-disk rewrite needs a retry on the
            // next load. No token, hash or id is printed.
            eprintln!("summrise-console: legacy sessions could not be persisted: {error}");
        }
    }

    rows.into_iter()
        .filter(|row| row.workspace.as_deref() == Some(own_hex.as_str()))
        .filter_map(|row| {
            Some(Session {
                token_hash: hex::decode_32(&row.token_hash)?,
                csrf: hex::decode_32(&row.csrf)?,
                expires_at_ms: row.expires_at_ms,
                workspace: *workspace,
                role: row.role,
                principal: match row.principal.as_deref() {
                    None => PrincipalId::OWNER,
                    Some(text) => PrincipalId::from_hex(text)?,
                },
            })
        })
        .filter(|session| session.expires_at_ms > now_ms)
        .collect()
}

/// Read the sessions the local workspace owns. The wrapper exists so every caller that has no
/// request-level principal yet resolves the workspace at load time rather than caching an id.
pub(crate) fn load_sessions(data: &Path, now_ms: u64) -> Vec<Session> {
    match Workspace::local(data) {
        Ok(workspace) => load_sessions_for(data, now_ms, &workspace.id),
        Err(_) => {
            eprintln!("summrise-console: no local workspace is available; starting signed out");
            Vec::new()
        }
    }
}

/// Write the sessions, atomically, so a crash mid-write cannot leave a half file behind.
///
/// The file holds credential-grade material (a session token's hash is enough to present the
/// cookie), so it is written by the store's credential writer: `0600` on Unix, and **no** recovery
/// copy — a `.bak` would keep a signed-out session alive on disk, which is the same rule the token
/// registry follows.
pub(crate) fn save_sessions(data: &Path, sessions: &[Session]) -> std::io::Result<()> {
    let rows: Vec<StoredSession> = sessions
        .iter()
        .map(|session| StoredSession {
            token_hash: hex::encode(&session.token_hash),
            csrf: hex::encode(&session.csrf),
            expires_at_ms: session.expires_at_ms,
            workspace: Some(session.workspace.as_hex()),
            role: session.role,
            principal: Some(session.principal.as_hex()),
        })
        .collect();
    save_stored_sessions(data, &rows)
}

fn save_stored_sessions(data: &Path, rows: &[StoredSession]) -> std::io::Result<()> {
    crate::store::write_json_atomic_without_backup(&sessions_path(data), rows)
}
