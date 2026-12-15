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

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use serde::Deserialize;
use summrise_core::grant::MAX_EPOCH_CREDENTIAL_AGE_MS;
use summrise_protocol::principal::Role as ClaimRole;
use summrise_protocol::{
    AssertionEnvelope, Audience, Policy, PrincipalAssertion, ServiceName, SubkeyCertificate,
    ASSERTION_VERSION, MAX_ASSERTION_TTL_MS,
};

use crate::workspace::{Principal, Role, Workspace, WorkspacePolicy};

/// The route the console mints on.
///
/// It is a constant, and the router mounts it only when the flag is on, because the route-document
/// guard scans `http.rs` for path literals: a flag-gated route that is absent at runtime must not
/// appear in that table as if it were always mounted. C1-7 owns the documented row.
pub const MINT_PATH: &str = "/principal/assertion";

/// The response header carrying the epoch subkey certificate beside a minted assertion.
///
/// It is the certificate, not a credential: an epoch, the subkey's public key, its issue time
/// and the root's signature. The subkey's seed never leaves its private file.
pub const SUBKEY_HEADER: &str = "x-summrise-subkey";

/// The lifetime a mint gets when the caller asks for none: five minutes.
///
/// Short by design: revocation lag is bounded by the assertion's life, and a client that needs
/// longer can ask again while its session lives. It is also the epoch credential max's own
/// scale - an assertion always carries a workspace epoch.
pub const DEFAULT_TTL_MS: u64 = 5 * 60 * 1000;

/// The request body: the holder key the assertion is bound to, the door it is for, and how long
/// the caller wants it to live.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MintRequest {
    /// The client's Ed25519 public key, 64 lowercase hex.
    pub holder: String,
    /// `workspace`, `device:<64 hex>` or `service:<name>`.
    pub audience: String,
    /// The requested lifetime; absent is [`DEFAULT_TTL_MS`], and the cap is
    /// [`MAX_ASSERTION_TTL_MS`].
    #[serde(default)]
    pub ttl_ms: Option<u64>,
}

/// The devices a permanent token may reach, carried so an assertion never outruns its token.
pub enum DeviceScope {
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
pub struct Caller {
    pub principal: Principal,
    /// Present only when the bearer was a token: the capability names its tool list projects to.
    pub services: Option<Vec<ServiceName>>,
    pub allow_destructive: bool,
    /// The token's device scope; `None` for a session.
    pub device_scope: Option<DeviceScope>,
    /// The token's own expiry: an assertion never outlives the credential it came from.
    pub credential_expires_at_ms: Option<u64>,
}

/// Why a mint was refused.
///
/// The set is closed and every variant is fieldless: the answer names one code, never an id,
/// workspace, role, service, holder key or signature back to the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MintRefusal {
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
    /// The configured epoch subkey does not chain to the workspace root (bad signature, revoked
    /// epoch, epoch mismatch or expiry), or the configured key is not the certificate's. A
    /// deployment fault, never something a request chose; it names no key material.
    SubkeyInvalid,
}

impl MintRefusal {
    /// The one wire code for this refusal.
    pub fn code(self) -> &'static str {
        match self {
            MintRefusal::InvalidHolder => "invalid_holder",
            MintRefusal::InvalidAudience => "invalid_audience",
            MintRefusal::InvalidTtl => "invalid_ttl",
            MintRefusal::PolicyDenied => "assertion_policy_denied",
            MintRefusal::ScopeDenied => "assertion_scope_denied",
            MintRefusal::ServiceUnrepresentable => "assertion_service_invalid",
            MintRefusal::ClaimsInvalid => "assertion_invalid",
            // The same closed code as any unbuildable claim: a caller learns nothing about the
            // deployment's keys from a refusal.
            MintRefusal::SubkeyInvalid => "assertion_invalid",
        }
    }

    /// Whether the refusal is an authority decision (403) rather than a malformed request (400).
    pub fn is_forbidden(self) -> bool {
        matches!(self, MintRefusal::PolicyDenied | MintRefusal::ScopeDenied)
    }
}

/// The signed claims, ready for the wire.
pub struct Minted {
    pub envelope: AssertionEnvelope,
    /// The epoch subkey certificate the signature chains to, when a subkey signed. The caller
    /// attaches it to the credential document; `None` is the root path and the unchanged wire.
    pub subkey: Option<SubkeyCertificate>,
}

/// The epoch subkey a mint may sign with instead of the root: the key, the root-signed
/// certificate that chains it to the root, and the verifier's revocation floor.
///
/// These types live in the protocol crate beside the producer that signs the certificate;
/// the device control role (C5b M3) mints with the same spelling, so there is one
/// definition, not a console copy and a device copy. This re-export is the transition
/// spelling every console caller already names.
pub use summrise_protocol::subkey::{Subkey, SubkeyMint};

/// The key one mint signs with, and the certificate to carry beside the document: the
/// configured subkey's when there is one, else the root's.
///
/// The one mint-side chain check every duty reuses: a subkey is believed only when its
/// certificate chains to this workspace's root public half at the document's own
/// `signed_epoch` and not below the configured floor, and only when the configured key is
/// the one the certificate names. Any failure is [`MintRefusal::SubkeyInvalid`] - a broken
/// subkey never silently falls back to the root. No subkey configured is the exact root
/// path, byte-for-byte, and carries no certificate.
pub fn subkey_signing_key<'a>(
    grant_key: &'a SigningKey,
    subkey: Option<SubkeyMint<'a>>,
    signed_epoch: u64,
    now_ms: u64,
) -> Result<(&'a SigningKey, Option<SubkeyCertificate>), MintRefusal> {
    // The chain check itself lives in the protocol crate (C5b M3 sink): it takes the root's
    // public half, which is all a subkey-only minter holds. This wrapper keeps the console's
    // two adaptations — the root path when no subkey is configured, and the one closed
    // `SubkeyInvalid` refusal for every chain failure.
    match subkey {
        None => Ok((grant_key, None)),
        Some(subkey) => {
            let (key, certificate) = summrise_protocol::subkey::subkey_signing_key(
                &grant_key.verifying_key(),
                subkey,
                signed_epoch,
                now_ms,
            )
            .map_err(|_| MintRefusal::SubkeyInvalid)?;
            Ok((key, Some(certificate)))
        }
    }
}

/// Build, validate and sign one assertion from verified state.
///
/// Order: the client-chosen facts (holder, audience, lifetime) are validated first, then the
/// workspace and credential narrowings, then the claims are signed.
pub fn mint(
    grant_key: &SigningKey,
    caller: &Caller,
    request: &MintRequest,
    workspace: &Workspace,
    now_ms: u64,
) -> Result<Minted, MintRefusal> {
    mint_with(grant_key, None, caller, request, workspace, now_ms)
}

/// [`mint`], optionally signing with an epoch subkey instead of the root.
///
/// A subkey is believed only when its certificate chains to this workspace's root
/// (`grant_key`'s public half), is at or above `min_epoch`, names the assertion's own
/// `grant_epoch` and is not expired - and only when the configured key is the one the
/// certificate names. Any failure is [`MintRefusal::SubkeyInvalid`]: a broken subkey never
/// silently falls back to the root, and never widens what the caller asked for.
pub fn mint_with(
    grant_key: &SigningKey,
    subkey: Option<SubkeyMint<'_>>,
    caller: &Caller,
    request: &MintRequest,
    workspace: &Workspace,
    now_ms: u64,
) -> Result<Minted, MintRefusal> {
    let assertion = prepare_assertion(caller, request, workspace, now_ms)?;
    // The root path is byte-for-byte what it always was; a subkey changes only which key
    // signs, after the chain that names it verified.
    let (signing, certificate) =
        subkey_signing_key(grant_key, subkey, assertion.grant_epoch, now_ms)?;
    Ok(sign_assertion(assertion, signing, certificate))
}

/// Mint with a deployment subkey only: no root signing arm at all (the hub control role holds no
/// root seed). The chain is checked against the root's public half at the assertion's own epoch
/// and under the subkey's floor; any failure is the one closed [`MintRefusal::SubkeyInvalid`].
pub fn mint_subkey_only(
    root: &VerifyingKey,
    subkey: &Subkey,
    caller: &Caller,
    request: &MintRequest,
    workspace: &Workspace,
    now_ms: u64,
) -> Result<Minted, MintRefusal> {
    let assertion = prepare_assertion(caller, request, workspace, now_ms)?;
    let (signing, certificate) = summrise_protocol::subkey::subkey_signing_key(
        root,
        subkey.mint(),
        assertion.grant_epoch,
        now_ms,
    )
    .map_err(|_| MintRefusal::SubkeyInvalid)?;
    Ok(sign_assertion(assertion, signing, Some(certificate)))
}

fn sign_assertion(
    assertion: PrincipalAssertion,
    signing: &SigningKey,
    certificate: Option<SubkeyCertificate>,
) -> Minted {
    let signature = signing.sign(assertion.canonical_message().as_bytes());
    Minted {
        envelope: AssertionEnvelope {
            assertion,
            signature: crate::hex::encode(&signature.to_bytes()),
        },
        subkey: certificate,
    }
}

fn prepare_assertion(
    caller: &Caller,
    request: &MintRequest,
    workspace: &Workspace,
    now_ms: u64,
) -> Result<PrincipalAssertion, MintRefusal> {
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
    Ok(assertion)
}

/// Mint with the deployment's subkey when one is configured, else the root path.
///
/// The `None` arm calls [`mint`] itself, so "no subkey configured" is the exact old call and
/// not a re-derivation of it.
pub fn mint_configured(
    grant_key: &SigningKey,
    subkey: Option<&Subkey>,
    caller: &Caller,
    request: &MintRequest,
    workspace: &Workspace,
    now_ms: u64,
) -> Result<Minted, MintRefusal> {
    match subkey {
        Some(subkey) => mint_with(
            grant_key,
            Some(subkey.mint()),
            caller,
            request,
            workspace,
            now_ms,
        ),
        None => mint(grant_key, caller, request, workspace, now_ms),
    }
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
pub fn services_from_tools(tools: &[String]) -> Result<Vec<ServiceName>, MintRefusal> {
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

    // -------------------------------------------------------------------------------------------
    // The epoch subkey: a configured subkey signs instead of the root, and only after its
    // certificate chains to the root. With no subkey the output is the root path, unchanged.
    // -------------------------------------------------------------------------------------------

    const SUBKEY_SEED: [u8; 32] = [0x43; 32];

    fn root() -> SigningKey {
        SigningKey::from_bytes(&SEED)
    }

    fn subkey() -> SigningKey {
        SigningKey::from_bytes(&SUBKEY_SEED)
    }

    /// The certificate for the fixture subkey at the workspace's epoch (1), issued at `now`.
    fn certificate(epoch: u64, issued_at_ms: u64) -> SubkeyCertificate {
        summrise_protocol::sign_subkey(&root(), epoch, &subkey().verifying_key(), issued_at_ms)
    }

    #[test]
    fn a_configured_subkey_signs_the_assertion_and_carries_its_certificate() {
        let open = workspace(WorkspacePolicy::Open, &[]);
        let cert = certificate(1, 1_000);
        let minted = mint_with(
            &root(),
            Some(SubkeyMint {
                key: &subkey(),
                certificate: &cert,
                min_epoch: 0,
            }),
            &caller(&open, None),
            &request("workspace", None),
            &open,
            1_000,
        )
        .expect("a subkey mint");
        assert_eq!(minted.subkey, Some(cert));
        let signature = ed25519_dalek::Signature::from_slice(
            &crate::hex::decode_bytes(&minted.envelope.signature).expect("hex"),
        )
        .expect("a signature");
        let message = minted.envelope.assertion.canonical_message();
        subkey()
            .verifying_key()
            .verify_strict(message.as_bytes(), &signature)
            .expect("the subkey signed");
        assert!(
            root()
                .verifying_key()
                .verify_strict(message.as_bytes(), &signature)
                .is_err(),
            "the root did not sign this one"
        );
    }

    #[test]
    fn without_a_subkey_the_mint_is_the_root_path_byte_for_byte() {
        let open = workspace(WorkspacePolicy::Open, &[]);
        let minted = mint(
            &root(),
            &caller(&open, None),
            &request("workspace", None),
            &open,
            1_000,
        )
        .expect("a mint");
        // Same shape as before the subkey path existed: no certificate member, and the
        // signature is exactly the root's over the same canonical message.
        assert_eq!(minted.subkey, None);
        let expected = root().sign(minted.envelope.assertion.canonical_message().as_bytes());
        assert_eq!(
            minted.envelope.signature,
            crate::hex::encode(&expected.to_bytes())
        );
        let value = minted.envelope.to_value();
        assert_eq!(
            value
                .as_object()
                .expect("an envelope object")
                .keys()
                .collect::<Vec<_>>(),
            vec!["assertion", "signature"],
            "the envelope wire is unchanged"
        );
    }

    #[test]
    fn a_broken_subkey_is_refused_not_fallen_back_to_the_root() {
        use summrise_protocol::MAX_SUBKEY_CERT_AGE_MS;

        let open = workspace(WorkspacePolicy::Open, &[]);
        let other_root = SigningKey::from_bytes(&[0x44; 32]);
        let cases = [
            (
                "bad root signature",
                summrise_protocol::sign_subkey(&other_root, 1, &subkey().verifying_key(), 1_000),
                0,
                1_000,
            ),
            ("revoked epoch", certificate(1, 1_000), 2, 1_000),
            (
                "epoch mismatch",
                summrise_protocol::sign_subkey(&root(), 2, &subkey().verifying_key(), 1_000),
                0,
                1_000,
            ),
            ("expired", certificate(1, 0), 0, MAX_SUBKEY_CERT_AGE_MS + 1),
        ];
        for (label, certificate, min_epoch, now_ms) in cases {
            assert_eq!(
                mint_with(
                    &root(),
                    Some(SubkeyMint {
                        key: &subkey(),
                        certificate: &certificate,
                        min_epoch,
                    }),
                    &caller(&open, None),
                    &request("workspace", None),
                    &open,
                    now_ms,
                )
                .err(),
                Some(MintRefusal::SubkeyInvalid),
                "{label}"
            );
        }
        // A certificate for another key than the configured one is refused too.
        let other_subkey = SigningKey::from_bytes(&[0x45; 32]);
        let cert = summrise_protocol::sign_subkey(&root(), 1, &other_subkey.verifying_key(), 1_000);
        assert_eq!(
            mint_with(
                &root(),
                Some(SubkeyMint {
                    key: &subkey(),
                    certificate: &cert,
                    min_epoch: 0,
                }),
                &caller(&open, None),
                &request("workspace", None),
                &open,
                1_000,
            )
            .err(),
            Some(MintRefusal::SubkeyInvalid),
            "the configured key is not the certificate's"
        );
    }
}
