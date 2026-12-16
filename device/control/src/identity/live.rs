//! The live identity over an opened hub control role (C5c-1).
//!
//! [`Identity`] is the one [`ControlIdentity`] implementation that actually mints: it verifies
//! the entry's typed operator token or spends its one-time login code, mints the workspace-audience
//! assertion under the role's current epoch subkey (`ControlRole::mint_assertion` →
//! `mint_subkey_only`; the root anchor, certificate chain and floor are the role's own — never a
//! second pin and never a root-signing arm), and owns the hashed refresh credentials in
//! `<control>/refresh.json`.
//!
//! - **Exchange** (typed token or login code) mints the owner facts from the workspace record
//!   (`Principal::admin(workspace.id)`: role `admin`, owner principal `00…00`) with a thirty-day
//!   refresh row. The answer carries the assertion JSON, the plaintext refresh (shown once), the
//!   expiry, the principal/workspace/role/epoch and the epoch subkey certificate.
//! - **Refresh** re-mints the row's own `workspace`, `role` and `principal_id` — a member row
//!   stays a member, never admin or the owner — caps the assertion lifetime at the row's expiry,
//!   and rotates the refresh hash in one atomic write; the old hash dies immediately (there is no
//!   grace copy in the control store; the entry's own grace/single-flight handles concurrent
//!   browser requests).
//! - **Revoke** removes the live row and answers `{revoked: true}`; unknown, expired, rotated and
//!   revoked credentials are the closed `bad_refresh`.
//!
//! A row naming another workspace is refused `bad_refresh` without being rotated or revoked, so a
//! refresh credential never mints across workspaces. Exchanges and refreshes are serialised by one
//! lock here, so a login code or refresh credential is spent exactly once even under concurrent
//! requests.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use ed25519_dalek::VerifyingKey;

use crate::hex;
use crate::mint::assertion::{Caller, MintRequest};
use crate::role::ControlRole;
use crate::serve::state::{Clock, SystemClock};
use crate::workspace::{Principal, PrincipalId, WorkspaceId};

use super::refresh::{RefreshCustody, RefreshError, REFRESH_FILE, REFRESH_LIFETIME_MS};
use super::{
    verify_operator_token, ControlIdentity, ControlRefusal, EntryCredential, ExchangeCredential,
    LoginCodeCustody, LoginCodeError, MintedLoginCode, RefreshReply,
};

/// Why the live identity could not be built over the opened control role.
#[derive(Debug)]
pub enum IdentityError {
    /// The refresh custody under `<control>/refresh.json` exists but is unreadable.
    RefreshStore {
        /// The path of the unreadable store.
        path: PathBuf,
    },
}

impl std::fmt::Display for IdentityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IdentityError::RefreshStore { path } => {
                write!(f, "the refresh custody {} is unreadable", path.display())
            }
        }
    }
}

impl std::error::Error for IdentityError {}

/// The hub control role's live identity: the one exchange/refresh authority over an opened role.
pub struct Identity {
    /// The opened control role: the workspace facts, root anchor, epoch subkey and operator
    /// token configuration all come from this one open (never a second store or pin).
    role: Arc<ControlRole>,
    /// The hashed refresh credentials under `<control>/refresh.json`.
    refresh: RefreshCustody,
    /// The clock the expiry and mint timestamps read (`SystemClock` in production, a test clock
    /// in the control suite).
    clock: Arc<dyn Clock>,
    /// Serialises exchanges and refreshes so a login code and a refresh credential are each
    /// spent exactly once.
    ops: Mutex<()>,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("refresh", &self.refresh.path())
            .field("workspace", &self.role.workspace_id().as_hex())
            .field("epoch", &self.role.grant_epoch())
            .finish_non_exhaustive()
    }
}

impl Identity {
    /// Build the identity over the opened control role with the wall clock.
    pub fn open(role: Arc<ControlRole>) -> Result<Self, IdentityError> {
        Self::open_with_clock(role, Arc::new(SystemClock))
    }

    /// Build the identity over the opened control role with an explicit clock.
    pub fn open_with_clock(
        role: Arc<ControlRole>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, IdentityError> {
        let path = role.control_dir.join(REFRESH_FILE);
        let refresh = RefreshCustody::open(&role.control_dir)
            .map_err(|_| IdentityError::RefreshStore { path: path.clone() })?;
        Ok(Self {
            role,
            refresh,
            clock,
            ops: Mutex::new(()),
        })
    }

    /// The refresh store path under the control directory.
    pub fn refresh_path(&self) -> &Path {
        self.refresh.path()
    }

    /// The login-code custody this identity spends from: `<control>/login.code`, with the
    /// configured lifetime (`login_code_ttl_ms`, 120_000 ms by default).
    pub fn login_code(&self) -> LoginCodeCustody {
        LoginCodeCustody::with_ttl(
            self.role.control_dir.clone(),
            self.role.config.login_code_ttl_ms,
        )
    }

    /// Mint one one-time login code for this workspace (the C5c-2 `--login-link` CLI's mint).
    pub fn mint_login_code(&self, now_ms: u64) -> Result<MintedLoginCode, LoginCodeError> {
        self.login_code().mint(&self.role.workspace_id(), now_ms)
    }

    fn lock_ops(&self) -> std::sync::MutexGuard<'_, ()> {
        self.ops
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Mint one assertion for `principal` bound to `holder`, under the role's current epoch subkey.
    ///
    /// `credential_expires_at_ms` is the cap the assertion never outlives: `now + 30 d` for an
    /// exchange, the refresh row's own expiry for a refresh.
    fn mint_credential(
        &self,
        holder: &str,
        principal: Principal,
        now_ms: u64,
        credential_expires_at_ms: u64,
    ) -> Result<EntryCredential, ControlRefusal> {
        let request = MintRequest {
            holder: holder.to_owned(),
            audience: "workspace".to_owned(),
            ttl_ms: None,
        };
        let caller = Caller {
            principal,
            services: None,
            allow_destructive: false,
            device_scope: None,
            credential_expires_at_ms: Some(credential_expires_at_ms),
        };
        let minted = self
            .role
            .mint_assertion(&caller, &request, now_ms)
            .map_err(|refusal| ControlRefusal::Refused(refusal.code()))?;
        let assertion = serde_json::to_string(&minted.envelope.to_value())
            .map_err(|_| ControlRefusal::Refused("assertion_invalid"))?;
        Ok(EntryCredential {
            assertion,
            // The caller fills the plaintext refresh; the custody only ever holds its hash.
            refresh: String::new(),
            expires_at_ms: minted.envelope.assertion.expires_at_ms,
            principal_id: caller.principal.principal.as_hex(),
            workspace: caller.principal.workspace.as_hex(),
            role: caller.principal.role,
            epoch: minted.envelope.assertion.grant_epoch,
            subkey: minted.subkey,
        })
    }

    /// Mint the owner credential for a verified operator token or login code, and issue its
    /// thirty-day refresh row. A refresh-store fault fails closed: no credential is returned.
    fn exchange_owner(&self, holder: &str, now_ms: u64) -> Result<EntryCredential, ControlRefusal> {
        let workspace = self.role.workspace_id();
        let expires_limit = now_ms.saturating_add(REFRESH_LIFETIME_MS);
        let mut credential =
            self.mint_credential(holder, Principal::admin(workspace), now_ms, expires_limit)?;
        let refresh = RefreshCustody::new_refresh();
        self.refresh
            .issue(
                &refresh,
                &credential.principal_id,
                &credential.workspace,
                credential.role,
                now_ms,
            )
            .map_err(|_| ControlRefusal::Refused("control_identity_unavailable"))?;
        credential.refresh = refresh;
        Ok(credential)
    }

    fn exchange_sync(
        &self,
        holder: &str,
        credential: ExchangeCredential<'_>,
    ) -> Result<EntryCredential, ControlRefusal> {
        if !valid_holder(holder) {
            return Err(ControlRefusal::Refused("invalid_holder"));
        }
        let now_ms = self.clock.now_ms();
        match credential {
            ExchangeCredential::Token(token) => {
                match verify_operator_token(&self.role.config.operator_token_file, token) {
                    Ok(()) => {}
                    Err(error) => {
                        if error.is_config_fault() {
                            eprintln!(
                                "summrise-control: the operator token file cannot be used: {error:?}"
                            );
                        }
                        return Err(ControlRefusal::BadCredential);
                    }
                }
                let _ops = self.lock_ops();
                self.exchange_owner(holder, now_ms)
            }
            ExchangeCredential::Code(code) => {
                let _ops = self.lock_ops();
                match self
                    .login_code()
                    .spend(code, &self.role.workspace_id(), now_ms)
                {
                    Ok(()) => {}
                    Err(LoginCodeError::Storage) => {
                        return Err(ControlRefusal::Refused("control_identity_unavailable"))
                    }
                    Err(_) => return Err(ControlRefusal::BadCredential),
                }
                self.exchange_owner(holder, now_ms)
            }
        }
    }

    fn refresh_sync(
        &self,
        holder: &str,
        refresh: &str,
        revoke: bool,
        _assertion: Option<&str>,
    ) -> Result<RefreshReply, ControlRefusal> {
        if !valid_holder(holder) {
            return Err(ControlRefusal::Refused("invalid_holder"));
        }
        let now_ms = self.clock.now_ms();
        let _ops = self.lock_ops();
        let row = match self.refresh.lookup(refresh, now_ms) {
            Ok(row) => row,
            Err(RefreshError::Unknown) => return Err(ControlRefusal::BadRefresh),
            Err(RefreshError::Storage) => {
                return Err(ControlRefusal::Refused("control_identity_unavailable"))
            }
        };
        // The row must name this role's workspace; a foreign row is refused closed and left
        // neither rotated nor revoked.
        if row.workspace != self.role.workspace_id().as_hex() {
            return Err(ControlRefusal::BadRefresh);
        }
        if revoke {
            // The refresh row is the authority for revocation; the optional assertion rides
            // along on the wire for compatibility and is never trusted or audited here.
            return match self.refresh.revoke(refresh, now_ms) {
                Ok(_) => Ok(RefreshReply::Revoked),
                Err(RefreshError::Unknown) => Err(ControlRefusal::BadRefresh),
                Err(RefreshError::Storage) => {
                    Err(ControlRefusal::Refused("control_identity_unavailable"))
                }
            };
        }
        let Some(workspace) = WorkspaceId::from_hex(&row.workspace) else {
            return Err(ControlRefusal::BadRefresh);
        };
        let Some(principal_id) = PrincipalId::from_hex(&row.principal_id) else {
            return Err(ControlRefusal::BadRefresh);
        };
        // Member safety: the role and principal come from the row, unchanged. Nothing here can
        // promote a member to admin or to the owner principal, and the owner principal is only
        // ever written by the owner exchange.
        let principal = Principal {
            workspace,
            role: row.role,
            principal: principal_id,
        };
        let mut credential = self.mint_credential(holder, principal, now_ms, row.expires_at_ms)?;
        let next = RefreshCustody::new_refresh();
        self.refresh
            .rotate(refresh, &next, now_ms)
            .map_err(|error| match error {
                RefreshError::Unknown => ControlRefusal::BadRefresh,
                RefreshError::Storage => ControlRefusal::Refused("control_identity_unavailable"),
            })?;
        credential.refresh = next;
        Ok(RefreshReply::Credential(credential))
    }
}

impl ControlIdentity for Identity {
    fn exchange<'a>(
        &'a self,
        holder: &'a str,
        credential: ExchangeCredential<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<EntryCredential, ControlRefusal>> + Send + 'a>> {
        Box::pin(async move { self.exchange_sync(holder, credential) })
    }

    fn refresh<'a>(
        &'a self,
        holder: &'a str,
        refresh: &'a str,
        revoke: bool,
        assertion: Option<&'a str>,
    ) -> Pin<Box<dyn Future<Output = Result<RefreshReply, ControlRefusal>> + Send + 'a>> {
        Box::pin(async move { self.refresh_sync(holder, refresh, revoke, assertion) })
    }
}

/// The holder key must be 64 lowercase hex naming an Ed25519 point — the same shape
/// `mint_subkey_only` validates, checked up front so a malformed holder never spends a login code
/// or rotates a refresh row.
fn valid_holder(holder: &str) -> bool {
    if holder.len() != 64
        || !holder
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return false;
    }
    hex::decode_32(holder)
        .and_then(|bytes| VerifyingKey::from_bytes(&bytes).ok())
        .is_some()
}
