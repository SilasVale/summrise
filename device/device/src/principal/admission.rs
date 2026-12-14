//! The admission vocabulary: the caller's context, the signed epoch outcome, the closed
//! refusal codes and the admitted identity.
//!
//! Split from `principal.rs` (first cut). `super::*` brings the parent module's imports.

use super::*;

/// The facts the caller injects: the workspace pin, the door being addressed and the local clock.
///
/// A pure context keeps the verifier testable without a device, a channel or a clock read. The pin
/// is a copy of P3-4's, never a live handle: verify cannot raise it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AssertionContext<'a> {
    /// `(workspace hex, epoch floor)`, or `None` on a device that has not enrolled yet.
    pub(crate) workspace_pin: Option<(&'a str, u64)>,
    /// The proof's door: `mcp:<64 hex>`, `panel:<64 hex>`, `ops:<64 hex>` or `page:<32 hex>`.
    pub(crate) target: &'a str,
    /// The device's local clock, in Unix milliseconds.
    pub(crate) now_ms: u64,
    /// `SUMMRISE_C4_MAX_AGE=1`: hold an epoch-bearing assertion to the one maximum age.
    pub(crate) enforce_max_age: bool,
    /// `SUMMRISE_C4_EPOCH_CONFIRM=1`: an equal-epoch claim needs a pin a signed fact confirmed.
    pub(crate) enforce_confirm: bool,
    /// Whether a signed fact has confirmed the pin. Only read when `enforce_confirm` is set.
    pub(crate) pin_confirmed: bool,
}

/// What an assertion's signed epoch means against the caller's pin.
///
/// `Raised` is reported, not applied: only P3-4's pin API may move a device's floor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EpochOutcome {
    /// The claim equals the pin (or there is no pin to compare it with).
    Unchanged,
    /// The claim is a higher signed fact; the caller may raise the pin to it.
    Raised(u64),
    /// The claim predates the pinned epoch.
    Stale,
}

/// Compare a signed epoch with a pinned one without touching the pin.
pub(crate) fn epoch_outcome(claim_epoch: u64, pin: Option<(&str, u64)>) -> EpochOutcome {
    match pin {
        None => EpochOutcome::Unchanged,
        Some((_, pinned)) if claim_epoch < pinned => EpochOutcome::Stale,
        Some((_, pinned)) if claim_epoch > pinned => EpochOutcome::Raised(claim_epoch),
        Some(_) => EpochOutcome::Unchanged,
    }
}

/// Why a principal credential was refused. Closed and fieldless: no variant carries an id, a
/// workspace, a role, a service, a signature or a time back to a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrincipalRefusal {
    /// A version was present but is not a shape this build knows.
    UnsupportedVersion,
    /// A member is absent, mistyped or violates a bound.
    Malformed,
    /// The workspace root signature does not verify.
    BadSignature,
    /// The holder's proof signature does not verify.
    BadHolderProof,
    /// The proof names an assertion other than the one presented.
    HolderMismatch,
    /// The proof names a request other than the one this door is serving.
    RequestMismatch,
    /// This device has no workspace pin to check the claim against.
    Unpinned,
    /// The assertion is for another workspace.
    WorkspaceMismatch,
    /// The assertion or the proof is for another door.
    AudienceMismatch,
    /// The assertion's issue time is beyond the skew window.
    NotYetValid,
    /// The assertion has expired, even allowing for skew.
    Expired,
    /// The assertion is epoch-bearing and older than the one maximum credential age allows.
    CredentialAge,
    /// The assertion's epoch equals the pin, but no signed fact has confirmed that pin: a device
    /// that was offline during a bump holds a pin that may be behind, so an equal epoch proves
    /// nothing on its own.
    EpochUnconfirmed,
    /// The workspace policy does not allow this audience at this door.
    PolicyDenied,
    /// The assertion predates the pinned epoch.
    StaleEpoch,
    /// The principal's role cannot use this door.
    RoleDenied,
    /// The named service is outside the claim's `services` list.
    ServiceDenied,
    /// The proof is outside the freshness window.
    ProofExpired,
    /// This holder proof has already been admitted here.
    Replay,
}

impl PrincipalRefusal {
    /// The one closed code a caller may log or return; it never embeds a claim.
    pub(crate) fn code(self) -> &'static str {
        match self {
            PrincipalRefusal::UnsupportedVersion => "unsupported_version",
            PrincipalRefusal::Malformed => "malformed",
            PrincipalRefusal::BadSignature => "bad_signature",
            PrincipalRefusal::BadHolderProof => "bad_holder_proof",
            PrincipalRefusal::HolderMismatch => "holder_mismatch",
            PrincipalRefusal::RequestMismatch => "request_mismatch",
            PrincipalRefusal::Unpinned => "unpinned",
            PrincipalRefusal::WorkspaceMismatch => "workspace_mismatch",
            PrincipalRefusal::AudienceMismatch => "audience_mismatch",
            PrincipalRefusal::NotYetValid => "not_yet_valid",
            PrincipalRefusal::Expired => "expired",
            PrincipalRefusal::CredentialAge => "credential_age",
            PrincipalRefusal::EpochUnconfirmed => "epoch_unconfirmed",
            PrincipalRefusal::PolicyDenied => "policy_denied",
            PrincipalRefusal::StaleEpoch => "stale_epoch",
            PrincipalRefusal::RoleDenied => "role_denied",
            PrincipalRefusal::ServiceDenied => "service_denied",
            PrincipalRefusal::ProofExpired => "proof_expired",
            PrincipalRefusal::Replay => "replay",
        }
    }
}

impl fmt::Display for PrincipalRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            PrincipalRefusal::UnsupportedVersion => "unsupported principal credential version",
            PrincipalRefusal::Malformed => "malformed principal credential",
            PrincipalRefusal::BadSignature => "the workspace root signature does not verify",
            PrincipalRefusal::BadHolderProof => "the holder proof signature does not verify",
            PrincipalRefusal::HolderMismatch => "the holder proof is for another assertion",
            PrincipalRefusal::RequestMismatch => "the holder proof is for another request",
            PrincipalRefusal::Unpinned => "this device has no pinned workspace",
            PrincipalRefusal::WorkspaceMismatch => "the assertion is not for this workspace",
            PrincipalRefusal::AudienceMismatch => "the assertion is not for this door",
            PrincipalRefusal::NotYetValid => "the assertion is not valid yet",
            PrincipalRefusal::Expired => "the assertion has expired",
            PrincipalRefusal::CredentialAge => {
                "the assertion is older than the allowed maximum age"
            }
            PrincipalRefusal::EpochUnconfirmed => {
                "this device has not confirmed the console's epoch yet"
            }
            PrincipalRefusal::PolicyDenied => "the workspace policy refuses this audience",
            PrincipalRefusal::StaleEpoch => "the assertion predates this device's epoch",
            PrincipalRefusal::RoleDenied => "the principal's role cannot use this door",
            PrincipalRefusal::ServiceDenied => "the named service is not in the claim",
            PrincipalRefusal::ProofExpired => "the holder proof is outside the freshness window",
            PrincipalRefusal::Replay => "this holder proof has already been used",
        };
        f.write_str(message)
    }
}

impl std::error::Error for PrincipalRefusal {}

/// The verified identity the caller may feed into its single authorization pass.
///
/// These fields are for the caller, never for a refusal line: no id or role is written to an audit
/// row by this module. `epoch_outcome` is the signed fact the caller must apply itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AdmittedPrincipal {
    /// The 32-hex principal id, carried for the caller's subject construction.
    pub(crate) principal: String,
    /// The workspace-scoped role the root signed.
    pub(crate) role: Role,
    /// The optional service narrowing, when the assertion narrows at all.
    pub(crate) services: Option<Vec<ServiceName>>,
    /// The signed epoch, for the caller's pin decision and audit of the fact.
    pub(crate) grant_epoch: u64,
    /// The signed destructive consent; the existing rule 3 still asks on its own.
    pub(crate) allow_destructive: bool,
    /// The assertion's expiry, for the synthesized grant at the door.
    pub(crate) expires_at_ms: u64,
    /// The holder key, for the replay log's key and the caller's label.
    pub(crate) holder: String,
    /// The mint's correlation nonce.
    pub(crate) assertion_nonce: String,
    /// What the caller should do with the signed epoch; this verifier never raises a pin.
    pub(crate) epoch_outcome: EpochOutcome,
}
