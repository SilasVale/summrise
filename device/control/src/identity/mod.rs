//! The identity seam between the hub entry's browser flow and the control role (C5c), plus the
//! custody primitives the control role owns: the one-time login code, the typed operator token
//! and the hashed refresh credentials.
//!
//! [`Identity`] implements [`ControlIdentity`] over the opened [`crate::role::ControlRole`]:
//! exchange (typed operator token or one-time login code) and refresh/revoke mint through the
//! role's epoch subkey only (`mint_subkey_only`, under the role's resolved root anchor, chain and
//! floor) and answer the entry's existing wire shapes. [`UnavailableIdentity`] remains the
//! closed default for a caller that wires no identity; it never falls back to a console session.
//!
//! Wire shapes (matching the console's `entry/upstream.rs` answers):
//! - exchange request: `{ holder, credential: { token } | { code } }`
//! - refresh request: `{ holder, refresh, revoke[, assertion] }`
//! - answers: `{ assertion, refresh, expires_at_ms, principal_id, workspace, role, epoch[, subkey] }`
//!   or `{ revoked: true }`; refusal codes are closed (`bad_credential`, `bad_refresh`, …).

mod live;
mod refresh;

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use summrise_protocol::SubkeyCertificate;

use crate::auth::constant_time_eq;
use crate::config::LOGIN_CODE_TTL_MS;
use crate::store::atomic;
use crate::workspace::{Role, WorkspaceId};
use crate::{hash, hex};

pub use live::{Identity, IdentityError};
pub use refresh::{
    RefreshCustody, RefreshError, RefreshRow, MAX_REFRESH_ROWS, REFRESH_FILE, REFRESH_LIFETIME_MS,
    REFRESH_SCHEMA,
};

/// The one-time login code's file under the control directory.
pub const LOGIN_CODE_FILE: &str = "login.code";

/// The login-code lifetime the custody primitive mints with unless configured otherwise: two
/// minutes, matching the console's old `--login-link` window.
pub const DEFAULT_LOGIN_CODE_TTL_MS: u64 = LOGIN_CODE_TTL_MS;

/// The credential a browser presents to exchange for an entry assertion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExchangeCredential<'a> {
    /// The typed operator token (64 hex).
    Token(&'a str),
    /// A one-time login code printed by the device CLI.
    Code(&'a str),
}

impl ExchangeCredential<'_> {
    /// The wire object the entry's `EntryCall` carries: `{"token": …}` or `{"code": …}`.
    pub fn to_value(&self) -> Value {
        match self {
            ExchangeCredential::Token(token) => json!({ "token": token }),
            ExchangeCredential::Code(code) => json!({ "code": code }),
        }
    }
}

/// One minted entry credential: the assertion the entry verifies offline, the refresh
/// credential it keeps hashed, and the facts it reports on `/session`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryCredential {
    /// The compact assertion envelope as JSON text (never a cookie, never logged).
    pub assertion: String,
    /// The refresh credential, shown once; its hash is the only stored form.
    pub refresh: String,
    /// When the assertion stops being valid, Unix milliseconds.
    pub expires_at_ms: u64,
    /// The principal the assertion names, 32 lowercase hex (the owner is 32 zeros).
    pub principal_id: String,
    /// The workspace the assertion belongs to, 32 lowercase hex.
    pub workspace: String,
    /// The role the assertion claims.
    pub role: Role,
    /// The workspace grant epoch the assertion names.
    pub epoch: u64,
    /// The epoch subkey certificate that signed the assertion, when a subkey signed.
    pub subkey: Option<SubkeyCertificate>,
}

impl EntryCredential {
    /// The answer object the console's exchange/refresh returned, key for key.
    pub fn to_value(&self) -> Value {
        let mut answer = json!({
            "assertion": self.assertion,
            "refresh": self.refresh,
            "expires_at_ms": self.expires_at_ms,
            "principal_id": self.principal_id,
            "workspace": self.workspace,
            "role": self.role.as_str(),
            "epoch": self.epoch,
        });
        if let Some(subkey) = &self.subkey {
            // The credential document's optional certificate member: absent is the root path,
            // byte for byte - no member is written when no subkey signed.
            answer["subkey"] = subkey.to_value();
        }
        answer
    }
}

impl Serialize for EntryCredential {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_value().serialize(serializer)
    }
}

/// What a refresh call answers: a rotated credential, or the acknowledgement that the refresh
/// was revoked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefreshReply {
    /// The old refresh credential is spent; this is the replacement.
    Credential(EntryCredential),
    /// `revoke` asked for the row to be removed and it was.
    Revoked,
}

impl RefreshReply {
    /// The answer object: a credential's members, or `{"revoked": true}`.
    pub fn to_value(&self) -> Value {
        match self {
            RefreshReply::Credential(credential) => credential.to_value(),
            RefreshReply::Revoked => json!({ "revoked": true }),
        }
    }
}

impl Serialize for RefreshReply {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_value().serialize(serializer)
    }
}

/// Why the identity seam refused an exchange or refresh. Closed codes; the default
/// implementation answers [`ControlRefusal::Refused`] with `control_identity_unavailable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlRefusal {
    /// No credential matched (wrong operator token, spent login code, wrong login code).
    BadCredential,
    /// The refresh credential names no live row (unknown, expired, rotated, revoked).
    BadRefresh,
    /// No identity is wired into this hub.
    Unavailable,
    /// Any other closed refusal code the implementation names (a static, bounded string).
    Refused(&'static str),
}

impl ControlRefusal {
    /// The one wire code for this refusal.
    pub fn code(self) -> &'static str {
        match self {
            ControlRefusal::BadCredential => "bad_credential",
            ControlRefusal::BadRefresh => "bad_refresh",
            ControlRefusal::Unavailable => "control_identity_unavailable",
            ControlRefusal::Refused(code) => code,
        }
    }
}

/// The entry ↔ control identity contract (design `c5b-m3b-design.md` §6.2).
///
/// The hub entry's `LocalControlPlane` passes the console's existing exchange/refresh payloads
/// through this seam and puts the answer back on the existing `EntryReply` wire. C5c-1
/// implements it over the opened [`crate::role::ControlRole`] as [`Identity`]; this crate also
/// ships [`UnavailableIdentity`] as the closed default for a hub that wires no identity.
pub trait ControlIdentity: Send + Sync {
    /// Exchange an operator token or a one-time login code for an entry credential, bound to
    /// `holder` (the entry process holder key).
    fn exchange<'a>(
        &'a self,
        holder: &'a str,
        credential: ExchangeCredential<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<EntryCredential, ControlRefusal>> + Send + 'a>>;

    /// Refresh an entry credential. `revoke` removes the refresh row (logout) and answers
    /// [`RefreshReply::Revoked`]; otherwise the old refresh credential is rotated out and the
    /// replacement returned.
    fn refresh<'a>(
        &'a self,
        holder: &'a str,
        refresh: &'a str,
        revoke: bool,
        assertion: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = Result<RefreshReply, ControlRefusal>> + Send + 'a>>;
}

/// The default identity: every exchange and refresh is refused closed with
/// `control_identity_unavailable`. Never a fallback to a console session or a cookie.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnavailableIdentity;

impl ControlIdentity for UnavailableIdentity {
    fn exchange<'a>(
        &'a self,
        _holder: &'a str,
        _credential: ExchangeCredential<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<EntryCredential, ControlRefusal>> + Send + 'a>> {
        Box::pin(async { Err(ControlRefusal::Refused("control_identity_unavailable")) })
    }

    fn refresh<'a>(
        &'a self,
        _holder: &'a str,
        _refresh: &'a str,
        _revoke: bool,
        _assertion: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = Result<RefreshReply, ControlRefusal>> + Send + 'a>> {
        Box::pin(async { Err(ControlRefusal::Refused("control_identity_unavailable")) })
    }
}

/// The on-disk form of a login code: the hash of the code, its expiry and the workspace that
/// issued it. The plaintext is never written: the code exists on disk only as SHA-256 hex, and
/// only for the minutes it lives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StoredLoginCode {
    code_hash: String,
    expires_at_ms: u64,
    #[serde(default)]
    workspace: Option<String>,
}

/// One minted login code: the plaintext to print in the link, and when it stops working.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MintedLoginCode {
    /// 64 lowercase hex, shown once; only its hash is written.
    pub code: String,
    /// When this code stops working, Unix milliseconds.
    pub expires_at_ms: u64,
}

/// Why a login code could not be minted or spent. Closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginCodeError {
    /// No code is waiting (never minted, already spent, or its file is unreadable).
    Missing,
    /// The code matched but its lifetime has passed; the file was removed so it cannot replay.
    Expired,
    /// The presented code did not match; the waiting code was left in place (a mistyped link
    /// is not an attack and must not burn the real code).
    Mismatch,
    /// The waiting code was issued for another workspace; left in place, refused without
    /// naming either workspace.
    ForeignWorkspace,
    /// The custody file could not be written.
    Storage,
}

impl LoginCodeError {
    /// The closed wire code for this refusal (`bad_credential` for every spend refusal).
    pub fn code(&self) -> &'static str {
        match self {
            LoginCodeError::Missing
            | LoginCodeError::Expired
            | LoginCodeError::Mismatch
            | LoginCodeError::ForeignWorkspace => "bad_credential",
            LoginCodeError::Storage => "control_identity_unavailable",
        }
    }
}

/// The one-time login-code custody under the control directory: hash on disk, a bounded
/// lifetime, one successful spend.
///
/// A code is minted as 32 bytes of OS randomness in hex, written as its SHA-256 under
/// `<control_dir>/login.code` (0600, atomic, no `.bak`), and spent at most once by the
/// workspace that issued it. A wrong or foreign code leaves the waiting code untouched; an
/// expired code removes it so it cannot replay.
#[derive(Clone, Debug)]
pub struct LoginCodeCustody {
    control_dir: PathBuf,
    ttl_ms: u64,
}

impl LoginCodeCustody {
    /// Custody under `control_dir` with the two-minute default lifetime.
    pub fn new(control_dir: impl Into<PathBuf>) -> Self {
        Self::with_ttl(control_dir, DEFAULT_LOGIN_CODE_TTL_MS)
    }

    /// Custody under `control_dir` with an explicit lifetime in milliseconds.
    pub fn with_ttl(control_dir: impl Into<PathBuf>, ttl_ms: u64) -> Self {
        Self {
            control_dir: control_dir.into(),
            ttl_ms,
        }
    }

    /// The file the hashed code lives in (`<control_dir>/login.code`).
    pub fn path(&self) -> PathBuf {
        self.control_dir.join(LOGIN_CODE_FILE)
    }

    /// The configured lifetime in milliseconds.
    pub fn ttl_ms(&self) -> u64 {
        self.ttl_ms
    }

    /// Mint one one-time code for `workspace`, replacing any waiting code. The plaintext is
    /// returned once and exists only as its hash on disk.
    pub fn mint(
        &self,
        workspace: &WorkspaceId,
        now_ms: u64,
    ) -> Result<MintedLoginCode, LoginCodeError> {
        let code = hex::encode(&crate::auth::random_32());
        let expires_at_ms = now_ms.saturating_add(self.ttl_ms);
        let stored = StoredLoginCode {
            code_hash: hash::sha256_hex(code.as_bytes()),
            expires_at_ms,
            workspace: Some(workspace.as_hex()),
        };
        atomic::create_data_dir(&self.control_dir).map_err(|_| LoginCodeError::Storage)?;
        atomic::write_json_atomic_without_backup(&self.path(), &stored)
            .map_err(|_| LoginCodeError::Storage)?;
        Ok(MintedLoginCode {
            code,
            expires_at_ms,
        })
    }

    /// Spend a presented code once for `workspace`: `Ok(())` only when the hash matched, the
    /// lifetime had not passed and the issuer was this workspace. A successful spend (and an
    /// expired code) removes the custody file; a wrong or foreign code leaves it in place.
    pub fn spend(
        &self,
        presented: &str,
        workspace: &WorkspaceId,
        now_ms: u64,
    ) -> Result<(), LoginCodeError> {
        let path = self.path();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(LoginCodeError::Missing)
            }
            Err(_) => return Err(LoginCodeError::Missing),
        };
        let stored: StoredLoginCode =
            serde_json::from_slice(&bytes).map_err(|_| LoginCodeError::Missing)?;
        let own_hex = workspace.as_hex();
        match stored.workspace.as_deref() {
            Some(issuer) if issuer != own_hex => return Err(LoginCodeError::ForeignWorkspace),
            // A code written without an issuer names no workspace and cannot be attributed to
            // this one; it is refused like a mismatch and left in place.
            None => return Err(LoginCodeError::ForeignWorkspace),
            Some(_) => {}
        }
        if stored.expires_at_ms <= now_ms {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(atomic::backup_path(&path));
            return Err(LoginCodeError::Expired);
        }
        let presented_hash = hash::sha256_hex(presented.as_bytes());
        if !constant_time_eq(presented_hash.as_bytes(), stored.code_hash.as_bytes()) {
            return Err(LoginCodeError::Mismatch);
        }
        std::fs::remove_file(&path).map_err(|_| LoginCodeError::Storage)?;
        let _ = std::fs::remove_file(atomic::backup_path(&path));
        Ok(())
    }
}

/// Mint one one-time login code for `workspace` under `control_dir` with an explicit lifetime.
///
/// The C5c-2 device CLI (`--login-link`) mints through [`Identity::mint_login_code`] (or this
/// helper with the role's `login_code_ttl_ms`); both write `<control>/login.code`, the one file
/// the control role's exchange spend reads. The plaintext is returned once and stored only as
/// its SHA-256.
pub fn mint_login_code(
    control_dir: impl AsRef<Path>,
    workspace: &WorkspaceId,
    now_ms: u64,
    ttl_ms: u64,
) -> Result<MintedLoginCode, LoginCodeError> {
    LoginCodeCustody::with_ttl(control_dir.as_ref(), ttl_ms).mint(workspace, now_ms)
}

/// Why the typed operator token could not verify. Closed; every variant answers
/// `bad_credential` on the wire (a deployment fault and a wrong secret are the same refusal to
/// a caller, and the difference is for the operator's log only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperatorTokenError {
    /// The token file could not be read.
    Unreadable,
    /// The token file is readable by someone other than its owner.
    InsecurePermissions(u32),
    /// The token file does not hold 64 lowercase hex characters.
    MalformedFile,
    /// The presented credential is not the configured operator token.
    Mismatch,
}

impl OperatorTokenError {
    /// The one wire code for this refusal.
    pub fn code(&self) -> &'static str {
        "bad_credential"
    }

    /// Whether this is a deployment fault rather than a caller's wrong credential.
    pub fn is_config_fault(&self) -> bool {
        !matches!(self, OperatorTokenError::Mismatch)
    }
}

/// Load the configured operator token (64 lowercase hex, private 0600 file, trailing newline
/// tolerated) as 32 bytes.
pub fn load_operator_token(path: &Path) -> Result<[u8; 32], OperatorTokenError> {
    check_private(path)?;
    let bytes = std::fs::read(path).map_err(|_| OperatorTokenError::Unreadable)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| OperatorTokenError::MalformedFile)?;
    hex::decode_32(text.trim()).ok_or(OperatorTokenError::MalformedFile)
}

/// Verify a presented operator token against the private token file in constant time.
///
/// The file is the authority: it must be 64 lowercase hex and private (0600 on Unix). A
/// malformed or wrongly-owned file is refused as a config fault, never compared loosely; a
/// wrong or malformed presentation is the same closed `Mismatch`.
pub fn verify_operator_token(path: &Path, presented: &str) -> Result<(), OperatorTokenError> {
    let expected = load_operator_token(path)?;
    let presented = hex::decode_32(presented).ok_or(OperatorTokenError::Mismatch)?;
    if constant_time_eq(&expected, &presented) {
        Ok(())
    } else {
        Err(OperatorTokenError::Mismatch)
    }
}

/// Refuse a token file that another local account can read. A missing file is the read's
/// business and is reported as unreadable.
fn check_private(path: &Path) -> Result<(), OperatorTokenError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let metadata = std::fs::metadata(path).map_err(|_| OperatorTokenError::Unreadable)?;
        let mode = metadata.permissions().mode() & 0o777;
        if mode != 0o600 {
            return Err(OperatorTokenError::InsecurePermissions(mode));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}
