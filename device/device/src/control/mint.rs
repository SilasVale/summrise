//! The control role's assertion and grant minting, ported from the console's
//! `assertion.rs` and `grants.rs` with the narrowing intact.
//!
//! The port is a move, not a rewrite: the same holder/audience/lifetime validation,
//! the same strict-policy and token-scope narrowings, the same grant lifetime bounds
//! and epoch-lifetime cap — and the same one chain check (`subkey_signing_key` in the
//! protocol crate) before any signature. What changes is only the host: the facts a
//! mint reads come from the hosted store's workspace record instead of the console's,
//! and the signer is always the configured epoch subkey. The control role holds no
//! root seed, so there is no root arm: a broken subkey is a refusal, and a legacy
//! epoch-0 grant (root-signed by definition in the console's rule) is refused here
//! rather than signed by an authority this role does not hold.

use ed25519_dalek::{Signature, Signer as _, VerifyingKey};
use serde::Deserialize;
use summrise_core::grant::{canonical_message, Grant, MAX_EPOCH_CREDENTIAL_AGE_MS};
use summrise_protocol::subkey::Subkey;
use summrise_protocol::{
    AssertionEnvelope, Audience, Policy, PrincipalAssertion, ServiceName, SubkeyCertificate,
    ASSERTION_VERSION, MAX_ASSERTION_TTL_MS,
};

use super::store::{ControlRole, StoredWorkspace};

/// The lifetime a mint gets when the caller asks for none: five minutes.
pub(crate) const DEFAULT_TTL_MS: u64 = 5 * 60 * 1000;

/// The request facts a mint may be asked for: the holder key, the door, the lifetime.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MintRequest {
    /// The client's Ed25519 public key, 64 lowercase hex.
    pub(crate) holder: String,
    /// `workspace`, `device:<64 hex>` or `service:<name>`.
    pub(crate) audience: String,
    /// The requested lifetime; absent is [`DEFAULT_TTL_MS`].
    #[serde(default)]
    pub(crate) ttl_ms: Option<u64>,
}

/// The devices a permanent token may reach, carried so an assertion never outruns
/// its token.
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
pub(crate) struct Caller {
    /// The principal id, 32 lowercase hex.
    pub(crate) principal: String,
    /// The caller's role.
    pub(crate) role: ControlRole,
    /// Present only when the bearer was a token: the capability names its tool list projects to.
    pub(crate) services: Option<Vec<ServiceName>>,
    pub(crate) allow_destructive: bool,
    /// The token's device scope; `None` for a session.
    pub(crate) device_scope: Option<DeviceScope>,
    /// The token's own expiry: an assertion never outlives the credential it came from.
    pub(crate) credential_expires_at_ms: Option<u64>,
}

/// Why a mint was refused. Closed and fieldless, the console mint's set.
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
    /// The claims built from hosted state did not validate.
    ClaimsInvalid,
    /// The configured epoch subkey does not chain to the pinned root at this epoch, or
    /// the configured key is not the certificate's. A deployment fault; it names no key
    /// material and never falls back to a root this role does not hold.
    SubkeyInvalid,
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
            MintRefusal::SubkeyInvalid => "assertion_invalid",
        }
    }

    /// Whether the refusal is an authority decision (403) rather than malformed (400).
    pub(crate) fn is_forbidden(self) -> bool {
        matches!(self, MintRefusal::PolicyDenied | MintRefusal::ScopeDenied)
    }
}

/// A minted assertion and the subkey certificate its signature chains to.
pub(crate) struct Minted {
    pub(crate) envelope: AssertionEnvelope,
    pub(crate) subkey: SubkeyCertificate,
}

/// Build, validate and sign one assertion from hosted state.
///
/// The order is the console mint's: client-chosen facts first (holder, audience,
/// lifetime), then the workspace and credential narrowings, then the claims are
/// signed — by the epoch subkey, after its certificate chain-checks to the pinned
/// root at the assertion's own epoch under the configured floor.
pub(crate) fn mint_assertion(
    root: &VerifyingKey,
    subkey: &Subkey,
    caller: &Caller,
    request: &MintRequest,
    workspace: &StoredWorkspace,
    now_ms: u64,
) -> Result<Minted, MintRefusal> {
    let holder = holder_key(&request.holder).ok_or(MintRefusal::InvalidHolder)?;
    let audience = Audience::parse(&request.audience).map_err(|_| MintRefusal::InvalidAudience)?;
    let requested_ttl = request.ttl_ms.unwrap_or(DEFAULT_TTL_MS);
    if requested_ttl == 0 || requested_ttl > MAX_ASSERTION_TTL_MS {
        return Err(MintRefusal::InvalidTtl);
    }
    // An epoch-bearing assertion may not outlive the one maximum credential age.
    let requested_ttl = requested_ttl.min(MAX_EPOCH_CREDENTIAL_AGE_MS);
    let mut expires_at_ms = now_ms.saturating_add(requested_ttl);
    if let Some(limit) = caller.credential_expires_at_ms {
        expires_at_ms = expires_at_ms.min(limit);
    }
    if expires_at_ms <= now_ms {
        return Err(MintRefusal::InvalidTtl);
    }
    let policy = match workspace.effective_policy() {
        super::store::ControlPolicy::Open => Policy::Open,
        super::store::ControlPolicy::Strict => Policy::Strict,
    };
    if policy == Policy::Strict {
        // Strict mints one granted device at a time.
        let Audience::Device(device) = &audience else {
            return Err(MintRefusal::PolicyDenied);
        };
        if !workspace.permits_device(device) {
            return Err(MintRefusal::PolicyDenied);
        }
    }
    if let Some(scope) = &caller.device_scope {
        let Audience::Device(device) = &audience else {
            return Err(MintRefusal::ScopeDenied);
        };
        if !scope.contains(device) {
            return Err(MintRefusal::ScopeDenied);
        }
    }
    let assertion = PrincipalAssertion {
        v: ASSERTION_VERSION,
        workspace: workspace.id.clone(),
        principal: caller.principal.clone(),
        role: caller.role.claim_role(),
        services: caller.services.clone(),
        grant_epoch: workspace.grant_epoch,
        issued_at_ms: now_ms,
        expires_at_ms,
        audience,
        policy,
        holder,
        allow_destructive: caller.allow_destructive,
        nonce: crate::entry::auth::random_hex(16),
    };
    assertion
        .validate()
        .map_err(|_| MintRefusal::ClaimsInvalid)?;
    let (signing, certificate) = summrise_protocol::subkey::subkey_signing_key(
        root,
        subkey.mint(),
        assertion.grant_epoch,
        now_ms,
    )
    .map_err(|_| MintRefusal::SubkeyInvalid)?;
    let signature = signing.sign(assertion.canonical_message().as_bytes());
    Ok(Minted {
        envelope: AssertionEnvelope {
            assertion,
            signature: super::hex_encode(&signature.to_bytes()),
        },
        subkey: certificate,
    })
}

/// The holder key as a point, or `None` for anything that is not 64 lowercase hex
/// naming one.
fn holder_key(holder: &str) -> Option<String> {
    if holder.len() != 64
        || !holder
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return None;
    }
    let mut bytes = [0u8; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&holder[index * 2..index * 2 + 2], 16).ok()?;
    }
    VerifyingKey::from_bytes(&bytes).ok()?;
    Some(holder.to_owned())
}

/// Project a token's tool list to the capability names a `services` claim carries.
/// A tool with no capability spelling is refused rather than dropped.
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

/// The shortest grant lifetime the console mint accepts, in seconds.
pub(crate) const MIN_GRANT_LIFETIME_S: u64 = 60;
/// The longest grant lifetime the console mint accepts, in seconds.
pub(crate) const MAX_GRANT_LIFETIME_S: u64 = 7 * 24 * 60 * 60;

/// Why a grant was refused (the console mint's closed set, plus the legacy epoch).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GrantError {
    /// No tools were requested.
    EmptyTools,
    /// A requested tool is not in the capability registry.
    UnknownTool,
    /// The requested lifetime is shorter than [`MIN_GRANT_LIFETIME_S`].
    ExpiryTooShort,
    /// The requested lifetime is longer than [`MAX_GRANT_LIFETIME_S`].
    ExpiryTooLong,
    /// An epoch-bearing grant was requested for longer than the credential max age.
    EpochLifetimeTooLong,
    /// The configured epoch subkey does not chain to the pinned root at this grant's
    /// epoch, or the configured key is not the certificate's.
    SubkeyInvalid,
    /// An epoch-0 (legacy, root-signed) grant was asked of the control role, which
    /// holds no root seed. Epoch-0 devices stay on the console path until age-out.
    LegacyEpoch,
}

/// A grant and its signature, with the certificate the signature chains to.
pub(crate) struct SignedGrant {
    pub(crate) grant: Grant,
    pub(crate) signature: Signature,
    pub(crate) subkey: SubkeyCertificate,
}

/// Validate a grant request and sign it with the epoch subkey.
///
/// The console `sign_with` order and bounds, with two control-role facts stated
/// plainly in the refusals: the signer is always the subkey (chain-checked first),
/// and an epoch-0 grant is [`GrantError::LegacyEpoch`], never a silent root signature.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sign_grant(
    root: &VerifyingKey,
    subkey: &Subkey,
    device_id: &str,
    tools: Vec<String>,
    expires_in_s: u64,
    allow_destructive: bool,
    now_ms: u64,
    grant_epoch: u64,
) -> Result<SignedGrant, GrantError> {
    if tools.is_empty() {
        return Err(GrantError::EmptyTools);
    }
    if tools
        .iter()
        .any(|tool| summrise_core::registry::tool(tool).is_none())
    {
        return Err(GrantError::UnknownTool);
    }
    if expires_in_s < MIN_GRANT_LIFETIME_S {
        return Err(GrantError::ExpiryTooShort);
    }
    if expires_in_s > MAX_GRANT_LIFETIME_S {
        return Err(GrantError::ExpiryTooLong);
    }
    if grant_epoch != 0 && expires_in_s * 1_000 > MAX_EPOCH_CREDENTIAL_AGE_MS {
        return Err(GrantError::EpochLifetimeTooLong);
    }
    if grant_epoch == 0 {
        return Err(GrantError::LegacyEpoch);
    }
    let expires_at_ms = now_ms.saturating_add(expires_in_s * 1_000);
    let grant = Grant {
        device_id: device_id.to_owned(),
        tools,
        expires_at_ms,
        allow_destructive,
        nonce: crate::entry::auth::random_hex(16),
        grant_epoch,
    };
    let (signing, certificate) = summrise_protocol::subkey::subkey_signing_key(
        root,
        subkey.mint(),
        grant.grant_epoch,
        now_ms,
    )
    .map_err(|_| GrantError::SubkeyInvalid)?;
    let signature = signing.sign(canonical_message(&grant).as_bytes());
    Ok(SignedGrant {
        grant,
        signature,
        subkey: certificate,
    })
}

/// [`sign_grant`] for one device in the shape that device can verify: a device that
/// never advertised the epoch pin claims epoch 0, which this role refuses (above)
/// instead of signing a legacy grant it has no key for.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sign_grant_for_device(
    root: &VerifyingKey,
    subkey: &Subkey,
    device_id: &str,
    tools: Vec<String>,
    expires_in_s: u64,
    allow_destructive: bool,
    now_ms: u64,
    epoch_claim: Option<u64>,
) -> Result<SignedGrant, GrantError> {
    sign_grant(
        root,
        subkey,
        device_id,
        tools,
        expires_in_s,
        allow_destructive,
        now_ms,
        epoch_claim.unwrap_or(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use ed25519_dalek::Verifier as _;
    use summrise_protocol::sign_subkey;

    use crate::control::store::ControlPolicy;

    const ROOT_SEED: [u8; 32] = [0x43; 32];
    const SUBKEY_SEED: [u8; 32] = [0x44; 32];
    const NOW: u64 = 1_700_000_000_000;
    const EPOCH: u64 = 3;

    fn root() -> SigningKey {
        SigningKey::from_bytes(&ROOT_SEED)
    }

    fn subkey_key() -> SigningKey {
        SigningKey::from_bytes(&SUBKEY_SEED)
    }

    fn subkey() -> Subkey {
        Subkey {
            key: subkey_key(),
            certificate: sign_subkey(&root(), EPOCH, &subkey_key().verifying_key(), NOW - 1_000),
            min_epoch: EPOCH,
        }
    }

    fn strict_workspace() -> StoredWorkspace {
        StoredWorkspace {
            id: "a".repeat(32),
            name: "test".to_owned(),
            policy: Some(ControlPolicy::Strict),
            principals: 2,
            granted: vec!["dev-1".to_owned()],
            grant_epoch: EPOCH,
            members: vec![],
        }
    }

    fn caller() -> Caller {
        Caller {
            principal: "b".repeat(32),
            role: ControlRole::Operator,
            services: None,
            allow_destructive: false,
            device_scope: None,
            credential_expires_at_ms: None,
        }
    }

    fn holder() -> String {
        super::super::hex_encode(SigningKey::from_bytes(&[9; 32]).verifying_key().as_bytes())
    }

    fn request(audience: &str) -> MintRequest {
        MintRequest {
            holder: holder(),
            audience: audience.to_owned(),
            ttl_ms: None,
        }
    }

    fn decode_signature(hex: &str) -> [u8; 64] {
        let mut out = [0u8; 64];
        for (index, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).expect("hex");
        }
        out
    }

    #[test]
    fn a_subkey_signed_assertion_chains_to_the_root() {
        let minted = mint_assertion(
            &root().verifying_key(),
            &subkey(),
            &caller(),
            &request(&format!("device:{}", "d".repeat(64))),
            &{
                let mut ws = strict_workspace();
                ws.policy = Some(ControlPolicy::Open);
                ws
            },
            NOW,
        )
        .expect("mints");
        let chained = minted
            .subkey
            .verify_chain(&root().verifying_key(), EPOCH, EPOCH, NOW)
            .expect("the certificate chains");
        assert_eq!(chained, subkey_key().verifying_key());
        let signature = Signature::from_bytes(&decode_signature(&minted.envelope.signature));
        assert!(
            chained
                .verify(
                    minted.envelope.assertion.canonical_message().as_bytes(),
                    &signature
                )
                .is_ok(),
            "the device side verifies the assertion offline"
        );
        assert_eq!(minted.envelope.assertion.grant_epoch, EPOCH);
    }

    #[test]
    fn strict_policy_and_token_scope_still_narrow_the_mint() {
        let workspace = strict_workspace();
        let ungranted = format!("device:{}", "d".repeat(64));
        assert_eq!(
            mint_assertion(
                &root().verifying_key(),
                &subkey(),
                &caller(),
                &request(&ungranted),
                &workspace,
                NOW
            )
            .err(),
            Some(MintRefusal::PolicyDenied)
        );
        assert_eq!(
            mint_assertion(
                &root().verifying_key(),
                &subkey(),
                &caller(),
                &request("workspace"),
                &workspace,
                NOW
            )
            .err(),
            Some(MintRefusal::PolicyDenied),
            "a workspace-wide assertion is refused under strict"
        );
        // The token scope narrows even an open workspace, exactly as on the console.
        let mut open = strict_workspace();
        open.policy = Some(ControlPolicy::Open);
        let mut scoped = caller();
        scoped.device_scope = Some(DeviceScope::Devices(vec!["dev-1".to_owned()]));
        assert_eq!(
            mint_assertion(
                &root().verifying_key(),
                &subkey(),
                &scoped,
                &request(&ungranted),
                &open,
                NOW
            )
            .err(),
            Some(MintRefusal::ScopeDenied)
        );
    }

    #[test]
    fn a_broken_subkey_is_refused_never_a_fallback() {
        let mut broken = subkey();
        broken.certificate = sign_subkey(
            &root(),
            EPOCH + 1,
            &subkey_key().verifying_key(),
            NOW - 1_000,
        );
        let mut ws = strict_workspace();
        ws.policy = Some(ControlPolicy::Open);
        assert_eq!(
            mint_assertion(
                &root().verifying_key(),
                &broken,
                &caller(),
                &request(&format!("device:{}", "d".repeat(64))),
                &ws,
                NOW
            )
            .err(),
            Some(MintRefusal::SubkeyInvalid)
        );
        // A bad holder is the first refusal, before any chain question.
        let mut bad = request("workspace");
        bad.holder = "zz".to_owned();
        assert_eq!(
            mint_assertion(
                &root().verifying_key(),
                &subkey(),
                &caller(),
                &bad,
                &ws,
                NOW
            )
            .err(),
            Some(MintRefusal::InvalidHolder)
        );
    }

    #[test]
    fn a_signed_grant_verifies_under_the_chained_key() {
        let signed = sign_grant(
            &root().verifying_key(),
            &subkey(),
            "dev-1",
            vec!["state.get".to_owned()],
            300,
            false,
            NOW,
            EPOCH,
        )
        .expect("signs");
        let chained = signed
            .subkey
            .verify_chain(&root().verifying_key(), EPOCH, EPOCH, NOW)
            .expect("chains");
        let signature = super::super::hex_encode(&signed.signature.to_bytes());
        assert!(
            summrise_core::grant::verify(&signed.grant, &signature, &chained).is_ok(),
            "the device grant door admits this grant"
        );
        // The bounds are the console mint's bounds.
        assert_eq!(
            sign_grant(
                &root().verifying_key(),
                &subkey(),
                "dev-1",
                vec![],
                300,
                false,
                NOW,
                EPOCH
            )
            .err(),
            Some(GrantError::EmptyTools)
        );
        assert_eq!(
            sign_grant(
                &root().verifying_key(),
                &subkey(),
                "dev-1",
                vec!["no.such.tool".to_owned()],
                300,
                false,
                NOW,
                EPOCH
            )
            .err(),
            Some(GrantError::UnknownTool)
        );
        assert_eq!(
            sign_grant(
                &root().verifying_key(),
                &subkey(),
                "dev-1",
                vec!["state.get".to_owned()],
                30,
                false,
                NOW,
                EPOCH
            )
            .err(),
            Some(GrantError::ExpiryTooShort)
        );
        // Epoch 0 is the legacy root path; this role holds no root seed.
        assert_eq!(
            sign_grant(
                &root().verifying_key(),
                &subkey(),
                "dev-1",
                vec!["state.get".to_owned()],
                300,
                false,
                NOW,
                0
            )
            .err(),
            Some(GrantError::LegacyEpoch)
        );
        assert_eq!(
            sign_grant_for_device(
                &root().verifying_key(),
                &subkey(),
                "dev-1",
                vec!["state.get".to_owned()],
                300,
                false,
                NOW,
                None
            )
            .err(),
            Some(GrantError::LegacyEpoch)
        );
    }
}
