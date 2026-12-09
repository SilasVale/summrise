//! Minting the portable principal assertion (C1-2).
//!
//! The console is the one holder of the workspace root key, so it is the one place that can say
//! *who a principal is* in a form a device verifies offline. This module builds those claims from
//! verified console state - never from the request - signs them, and answers with the envelope;
//! the client keeps its holder key and builds the proofs itself (C1-6). Nothing here authorizes a
//! call: the device's one `summrise_core::auth::authorize` pass stays the only decision.
//!
//! The assertion is additive and optional. The route is mounted only behind
//! `SUMMRISE_C1_ASSERTIONS`, the legacy session/token paths are untouched, and nothing here is
//! persisted: the credential exists in the response and in the caller's memory.

use ed25519_dalek::{Signer, SigningKey};
use serde::Deserialize;
use summrise_core::grant::MAX_EPOCH_CREDENTIAL_AGE_MS;
use summrise_protocol::principal::Role as ClaimRole;
use summrise_protocol::{
    AssertionEnvelope, Audience, Policy, PrincipalAssertion, ServiceName, ASSERTION_VERSION,
    MAX_ASSERTION_TTL_MS,
};

use crate::workspace::{Principal, Role, Workspace, WorkspacePolicy};

/// The route the console mints on.
///
/// It is a constant, and the router mounts it only when the flag is on, because the route-document
/// guard scans `http.rs` for path literals: a flag-gated route that is absent at runtime must not
/// appear in that table as if it were always mounted. C1-7 owns the documented row.
pub(crate) const MINT_PATH: &str = "/principal/assertion";

/// The lifetime a mint gets when the caller asks for none: five minutes.
///
/// Short by design: revocation lag is bounded by the assertion's life, and a client that needs
/// longer can ask again while its session lives. It is also the epoch credential max's own
/// scale - an assertion always carries a workspace epoch.
pub(crate) const DEFAULT_TTL_MS: u64 = 5 * 60 * 1000;

/// The request body: the holder key the assertion is bound to, the door it is for, and how long
/// the caller wants it to live.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MintRequest {
    /// The client's Ed25519 public key, 64 lowercase hex.
    pub(crate) holder: String,
    /// `workspace`, `device:<64 hex>` or `service:<name>`.
    pub(crate) audience: String,
    /// The requested lifetime; absent is [`DEFAULT_TTL_MS`], and the cap is
    /// [`MAX_ASSERTION_TTL_MS`].
    #[serde(default)]
    pub(crate) ttl_ms: Option<u64>,
}

/// The devices a permanent token may reach, carried so an assertion never outruns its token.
pub(crate) enum DeviceScope {
    /// A device token: exactly one machine.
    Device(String),
    /// A fleet token: the recorded list.
    Devices(Vec<String>),
}

impl DeviceScope {
    /// Whether the token that authenticated this mint may reach `device`.
    fn contains(&self, device: &str) -> bool {
        match self {
            DeviceScope::Device(only) => only == device,
            DeviceScope::Devices(ids) => ids.iter().any(|id| id == device),
        }
    }
}

/// One verified caller, reduced to the facts a mint may claim.
///
/// A session caller carries its principal and role; a permanent-token caller carries the token's
/// role claim, its service ceiling and the devices it may reach. The request never fills any of it.
pub(crate) struct Caller {
    pub(crate) principal: Principal,
    /// Present only when the bearer was a token: the capability names its tool list projects to.
    pub(crate) services: Option<Vec<ServiceName>>,
    pub(crate) allow_destructive: bool,
    /// The token's device scope; `None` for a session.
    pub(crate) device_scope: Option<DeviceScope>,
    /// The token's own expiry: an assertion never outlives the credential it came from.
    pub(crate) credential_expires_at_ms: Option<u64>,
}

/// Why a mint was refused.
///
/// The set is closed and every variant is fieldless: the answer names one code, never an id,
/// workspace, role, service, holder key or signature back to the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MintRefusal {
    /// The holder is not exactly 64 lowercase hex characters naming an Ed25519 point.
    InvalidHolder,
    /// The audience is not one of the v1 spellings.
    InvalidAudience,
    /// The lifetime is zero, past the cap, or past the credential it was minted from.
    InvalidTtl,
    /// The workspace's strict profile refuses this audience.
    PolicyDenied,
    /// The token that authenticated the mint may not reach the audience it asked for.
    ScopeDenied,
    /// A token tool has no capability name the assertion's `services` claim can carry.
    ServiceUnrepresentable,
    /// The claims built from console state did not validate: an internal inconsistency, never
    /// something a request chose.
    ClaimsInvalid,
}

impl MintRefusal {
    /// The one wire code for this refusal.
    pub(crate) fn code(self) -> &'static str {
        match self {
            MintRefusal::InvalidHolder => "invalid_holder",
            MintRefusal::InvalidAudience => "invalid_audience",
            MintRefusal::InvalidTtl => "invalid_ttl",
            MintRefusal::PolicyDenied => "assertion_policy_denied",
            MintRefusal::ScopeDenied => "assertion_scope_denied",
            MintRefusal::ServiceUnrepresentable => "assertion_service_invalid",
            MintRefusal::ClaimsInvalid => "assertion_invalid",
        }
    }

    /// Whether the refusal is an authority decision (403) rather than a malformed request (400).
    pub(crate) fn is_forbidden(self) -> bool {
        matches!(self, MintRefusal::PolicyDenied | MintRefusal::ScopeDenied)
    }
}

/// The signed claims, ready for the wire.
pub(crate) struct Minted {
    pub(crate) envelope: AssertionEnvelope,
}

/// Build, validate and sign one assertion from verified state.
///
/// Order: the client-chosen facts (holder, audience, lifetime) are validated first, then the
/// workspace and credential narrowings, then the claims are signed.
pub(crate) fn mint(
    grant_key: &SigningKey,
    caller: &Caller,
    request: &MintRequest,
    workspace: &Workspace,
    now_ms: u64,
) -> Result<Minted, MintRefusal> {
    // The holder key is the only client-chosen claim: it must be a real Ed25519 point, or the
    // assertion could never be proven by anyone.
    let holder = holder_key(&request.holder).ok_or(MintRefusal::InvalidHolder)?;

    let audience = Audience::parse(&request.audience).map_err(|_| MintRefusal::InvalidAudience)?;

    let requested_ttl = request.ttl_ms.unwrap_or(DEFAULT_TTL_MS);
    if requested_ttl == 0 || requested_ttl > MAX_ASSERTION_TTL_MS {
        return Err(MintRefusal::InvalidTtl);
    }
    // The assertion carries the workspace epoch, so it is held to the one maximum age even when
    // the caller asks for the (longer) assertion cap: a revocation claim may not outlive it.
    let requested_ttl = requested_ttl.min(MAX_EPOCH_CREDENTIAL_AGE_MS);
    let mut expires_at_ms = now_ms.saturating_add(requested_ttl);
    if let Some(limit) = caller.credential_expires_at_ms {
        // The assertion is a child of the credential that asked for it: it may die sooner,
        // never later.
        expires_at_ms = expires_at_ms.min(limit);
    }
    if expires_at_ms <= now_ms {
        return Err(MintRefusal::InvalidTtl);
    }

    let policy = match workspace.effective_policy() {
        WorkspacePolicy::Open => Policy::Open,
        WorkspacePolicy::Strict => Policy::Strict,
    };
    if policy == Policy::Strict {
        // Strict mints one granted device at a time: a workspace-wide assertion (and an ungranted
        // device) is refused here, before any device has to decide it.
        let Audience::Device(device) = &audience else {
            return Err(MintRefusal::PolicyDenied);
        };
        if !workspace.permits_device(device) {
            return Err(MintRefusal::PolicyDenied);
        }
    }
    if let Some(scope) = &caller.device_scope {
        // A token's assertion reaches only the devices its token reaches: the audience is where
        // a narrower token would otherwise be widened by a root-signed credential.
        let Audience::Device(device) = &audience else {
            return Err(MintRefusal::ScopeDenied);
        };
        if !scope.contains(device) {
            return Err(MintRefusal::ScopeDenied);
        }
    }

    let assertion = PrincipalAssertion {
        v: ASSERTION_VERSION,
        workspace: workspace.id.as_hex(),
        principal: caller.principal.principal.as_hex(),
        role: claim_role(caller.principal.role),
        services: caller.services.clone(),
        grant_epoch: workspace.grant_epoch,
        issued_at_ms: now_ms,
        expires_at_ms,
        audience,
        policy,
        holder,
        allow_destructive: caller.allow_destructive,
        // Sixteen random bytes per mint, the grant's own rule: it correlates a mint with its
        // uses without being a credential.
        nonce: crate::hex::encode(&crate::auth::random_32()[..16]),
    };
    assertion
        .validate()
        .map_err(|_| MintRefusal::ClaimsInvalid)?;
    let signature = grant_key.sign(assertion.canonical_message().as_bytes());

    Ok(Minted {
        envelope: AssertionEnvelope {
            assertion,
            signature: crate::hex::encode(&signature.to_bytes()),
        },
    })
}

/// The holder key as a point, or `None` for anything that is not 64 lowercase hex naming one.
fn holder_key(holder: &str) -> Option<String> {
    if holder.len() != 64
        || !holder
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return None;
    }
    let bytes: [u8; 32] = crate::hex::decode_bytes(holder)?.try_into().ok()?;
    ed25519_dalek::VerifyingKey::from_bytes(&bytes).ok()?;
    Some(holder.to_owned())
}

/// The console's role as the wire's claim: the three names are the same set.
fn claim_role(role: Role) -> ClaimRole {
    match role {
        Role::Member => ClaimRole::Member,
        Role::Operator => ClaimRole::Operator,
        Role::Admin => ClaimRole::Admin,
    }
}

/// Project a token's tool list to the capability names a `services` claim carries.
///
/// Every tool name is namespaced by its capability (`files.read` is `files`), and the device's
/// check reads exactly that capability from its registry. A tool that has no capability spelling
/// is refused rather than dropped: dropping it would widen the assertion past its token.
pub(crate) fn services_from_tools(tools: &[String]) -> Result<Vec<ServiceName>, MintRefusal> {
    if tools.is_empty() {
        return Err(MintRefusal::ServiceUnrepresentable);
    }
    let mut services: Vec<ServiceName> = Vec::new();
    for tool in tools {
        let capability = tool.split('.').next().unwrap_or(tool);
        let name =
            ServiceName::parse(capability).map_err(|_| MintRefusal::ServiceUnrepresentable)?;
        if !services.contains(&name) {
            services.push(name);
        }
    }
    if services.is_empty() || services.len() > summrise_protocol::MAX_SERVICES {
        return Err(MintRefusal::ServiceUnrepresentable);
    }
    Ok(services)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::PrincipalId;
    use summrise_protocol::principal::Policy as ClaimPolicy;

    const SEED: [u8; 32] = [0x42; 32];

    fn workspace(policy: WorkspacePolicy, granted: &[&str]) -> Workspace {
        let mut workspace = Workspace::fixture(7);
        workspace.policy = Some(policy);
        workspace.granted = granted.iter().map(|id| (*id).to_owned()).collect();
        workspace
    }

    fn caller(workspace: &Workspace, device_scope: Option<DeviceScope>) -> Caller {
        Caller {
            principal: Principal {
                workspace: workspace.id,
                role: Role::Operator,
                principal: PrincipalId::OWNER,
            },
            services: None,
            allow_destructive: false,
            device_scope,
            credential_expires_at_ms: None,
        }
    }

    fn holder() -> String {
        crate::hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[9; 32])
                .verifying_key()
                .as_bytes(),
        )
    }

    fn request(audience: &str, ttl_ms: Option<u64>) -> MintRequest {
        MintRequest {
            holder: holder(),
            audience: audience.to_owned(),
            ttl_ms,
        }
    }

    #[test]
    fn a_strict_workspace_mints_only_a_granted_device() {
        let key = SigningKey::from_bytes(&SEED);
        let granted_device = "ab".repeat(32);
        let strict = workspace(WorkspacePolicy::Strict, &[granted_device.as_str()]);
        assert_eq!(
            mint(
                &key,
                &caller(&strict, None),
                &request("workspace", None),
                &strict,
                1_000
            )
            .err(),
            Some(MintRefusal::PolicyDenied)
        );
        let ungranted = format!("device:{}", "cd".repeat(32));
        assert_eq!(
            mint(
                &key,
                &caller(&strict, None),
                &request(&ungranted, None),
                &strict,
                1_000
            )
            .err(),
            Some(MintRefusal::PolicyDenied)
        );
        let granted = format!("device:{granted_device}");
        assert!(mint(
            &key,
            &caller(&strict, None),
            &request(&granted, None),
            &strict,
            1_000
        )
        .is_ok());
    }

    #[test]
    fn the_ttl_is_bounded_and_never_outlives_its_credential() {
        let key = SigningKey::from_bytes(&SEED);
        let open = workspace(WorkspacePolicy::Open, &[]);
        assert_eq!(
            mint(
                &key,
                &caller(&open, None),
                &request("workspace", Some(0)),
                &open,
                1_000
            )
            .err(),
            Some(MintRefusal::InvalidTtl)
        );
        assert_eq!(
            mint(
                &key,
                &caller(&open, None),
                &request("workspace", Some(MAX_ASSERTION_TTL_MS + 1)),
                &open,
                1_000
            )
            .err(),
            Some(MintRefusal::InvalidTtl)
        );
        let mut short_lived = caller(&open, None);
        short_lived.credential_expires_at_ms = Some(1_500);
        let minted = mint(
            &key,
            &short_lived,
            &request("workspace", Some(MAX_ASSERTION_TTL_MS)),
            &open,
            1_000,
        )
        .expect("a capped mint");
        assert_eq!(minted.envelope.assertion.expires_at_ms, 1_500);
    }

    #[test]
    fn a_token_projects_capabilities_deduped_and_refuses_an_unnameable_tool() {
        let services = services_from_tools(&[
            "files.read".to_owned(),
            "files.write".to_owned(),
            "memory.search".to_owned(),
        ])
        .expect("capabilities");
        assert_eq!(
            services,
            vec![
                ServiceName::parse("files").unwrap(),
                ServiceName::parse("memory").unwrap()
            ]
        );
        assert_eq!(
            services_from_tools(&["Bad_Tool.x".to_owned()]).err(),
            Some(MintRefusal::ServiceUnrepresentable)
        );
        assert_eq!(
            services_from_tools(&[]).err(),
            Some(MintRefusal::ServiceUnrepresentable)
        );
    }

    #[test]
    fn an_assertion_ttl_is_clamped_to_the_epoch_max() {
        let key = SigningKey::from_bytes(&SEED);
        let open = workspace(WorkspacePolicy::Open, &[]);
        let requested = mint(
            &key,
            &caller(&open, None),
            &request("workspace", Some(MAX_ASSERTION_TTL_MS)),
            &open,
            1_000,
        )
        .expect("a mint");
        assert_eq!(
            requested.envelope.assertion.expires_at_ms - requested.envelope.assertion.issued_at_ms,
            summrise_core::grant::MAX_EPOCH_CREDENTIAL_AGE_MS,
            "the one-hour request is clamped to the epoch credential max"
        );
        let default = mint(
            &key,
            &caller(&open, None),
            &request("workspace", None),
            &open,
            1_000,
        )
        .expect("a mint");
        assert_eq!(
            default.envelope.assertion.expires_at_ms - default.envelope.assertion.issued_at_ms,
            DEFAULT_TTL_MS
        );
        assert_eq!(
            DEFAULT_TTL_MS,
            5 * 60 * 1_000,
            "the default lifetime is five minutes"
        );
    }

    #[test]
    fn the_mint_claims_the_role_and_policy_in_force() {
        let key = SigningKey::from_bytes(&SEED);
        let open = workspace(WorkspacePolicy::Open, &[]);
        let minted = mint(
            &key,
            &caller(&open, None),
            &request("workspace", None),
            &open,
            1_000,
        )
        .expect("a mint");
        let claims = &minted.envelope.assertion;
        assert_eq!(claims.role, ClaimRole::Operator);
        assert_eq!(claims.policy, ClaimPolicy::Open);
        assert_eq!(claims.principal, "00".repeat(16));
        assert_eq!(claims.workspace, "07".repeat(16));
        assert_eq!(claims.grant_epoch, 1);
        assert_eq!(claims.expires_at_ms - claims.issued_at_ms, DEFAULT_TTL_MS);
        let signature = ed25519_dalek::Signature::from_slice(
            &crate::hex::decode_bytes(&minted.envelope.signature).expect("hex"),
        )
        .expect("a signature");
        key.verifying_key()
            .verify_strict(claims.canonical_message().as_bytes(), &signature)
            .expect("the root signed the canonical message");
    }
}
