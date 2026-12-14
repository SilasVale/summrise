//! The refusal vocabulary of the one admission pass: why a frame was not admitted.
//!
//! Every variant is a closed, typed fact: the audit line records its `error_kind`, the caller
//! reads its `message`, and nothing here carries a raw error string that could leak a key or an id.

use summrise_protocol::route::RouteError;

/// Why a frame was refused before the request could run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GrantRefusal {
    /// The frame carries no grant at all.
    NoGrant,
    /// The signature is absent, malformed, or not the pinned console key's.
    BadSignature,
    /// The grant is authentic but names a different device.
    DeviceMismatch,
    /// The grant is authentic but has expired, even allowing for clock skew.
    Expired,
    /// The grant is authentic and live, but does not cover the tool the request names.
    ToolNotCovered,
    /// The grant is authentic and live, and this device has already admitted it. A captured frame
    /// run twice is two side effects from one consent, which is what the nonce exists to stop.
    Replay,
    /// The grant predates the epoch this device pinned from a signed control fact.
    StaleEpoch,
    /// The grant is epoch-bearing and older than the one maximum credential age allows.
    CredentialAge,
    /// The grant's epoch equals the pin, but no signed fact has confirmed that pin yet: the
    /// device may have missed a bump while it was offline, so an equal epoch proves nothing.
    EpochUnconfirmed,
    /// The principal credential was refused; the closed code is the only detail that may escape.
    PrincipalDenied(&'static str),
    /// The route binding was refused; the closed route code is the only detail that may escape.
    Route(RouteError),
    /// The channel's peer is named in the console's signed revocation snapshot.
    PeerRevoked,
}

impl GrantRefusal {
    /// The closed-set name the audit line records.
    pub(crate) fn error_kind(self) -> &'static str {
        match self {
            GrantRefusal::NoGrant => "no_grant",
            GrantRefusal::BadSignature => "bad_grant",
            GrantRefusal::DeviceMismatch => "grant_device_mismatch",
            GrantRefusal::Expired => "grant_expired",
            GrantRefusal::ToolNotCovered => "tool_not_covered",
            GrantRefusal::Replay => "replay",
            GrantRefusal::StaleEpoch => "stale_epoch",
            GrantRefusal::CredentialAge => "credential_age",
            GrantRefusal::EpochUnconfirmed => "epoch_unconfirmed",
            GrantRefusal::PrincipalDenied(_) => "principal_denied",
            GrantRefusal::Route(error) => match error {
                RouteError::UnsupportedVersion | RouteError::Malformed => "bad_route",
                RouteError::BadSignature => "bad_grant",
                RouteError::EpochStale => "stale_epoch",
                RouteError::Expired => "grant_expired",
                RouteError::TargetMismatch => "grant_device_mismatch",
                RouteError::CallerMismatch => "route_caller_mismatch",
                RouteError::WrongDoor => "wrong_door",
            },
            GrantRefusal::PeerRevoked => "revoked_peer",
        }
    }

    /// The closed detail an audit row may carry: the principal code when there is one.
    pub(crate) fn detail(self) -> &'static str {
        match self {
            GrantRefusal::PrincipalDenied(code) => code,
            other => other.error_kind(),
        }
    }

    /// The sentence the caller reads.
    pub(crate) fn message(self) -> &'static str {
        match self {
            GrantRefusal::NoGrant => "the frame carries no console grant",
            GrantRefusal::BadSignature => "the console grant signature does not verify",
            GrantRefusal::DeviceMismatch => "the console grant is for a different device",
            GrantRefusal::Expired => "the console grant has expired",
            GrantRefusal::ToolNotCovered => "tool not permitted by grant",
            GrantRefusal::Replay => "this console grant has already been used on this device",
            GrantRefusal::StaleEpoch => "the console grant predates this device's current epoch",
            GrantRefusal::CredentialAge => {
                "the console grant is older than the allowed maximum age"
            }
            GrantRefusal::EpochUnconfirmed => {
                "this device has not confirmed the console's epoch yet"
            }
            GrantRefusal::PrincipalDenied(_) => "the principal credential was refused",
            GrantRefusal::Route(error) => match error {
                RouteError::UnsupportedVersion => {
                    "the route grant's version is not one this device reads"
                }
                RouteError::Malformed => "the route grant is malformed",
                RouteError::BadSignature => "the route grant signature does not verify",
                RouteError::EpochStale => "the route grant predates this device's current epoch",
                RouteError::Expired => "the route grant has expired",
                RouteError::TargetMismatch => "the route grant is for a different device",
                RouteError::CallerMismatch => "the route grant names a different caller",
                RouteError::WrongDoor => {
                    "the route grant names a service this device does not serve"
                }
            },
            GrantRefusal::PeerRevoked => "this peer has been revoked",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_refusal_has_a_distinct_audit_kind_and_a_sentence() {
        let refusals = [
            GrantRefusal::NoGrant,
            GrantRefusal::BadSignature,
            GrantRefusal::DeviceMismatch,
            GrantRefusal::Expired,
            GrantRefusal::ToolNotCovered,
        ];
        let mut kinds: Vec<&str> = refusals
            .iter()
            .map(|refusal| refusal.error_kind())
            .collect();
        kinds.sort_unstable();
        kinds.dedup();
        assert_eq!(
            kinds.len(),
            refusals.len(),
            "the audit kinds are a closed set with no collisions: {kinds:?}"
        );
        for refusal in refusals {
            assert!(
                !refusal.message().is_empty(),
                "{refusal:?} needs a sentence"
            );
        }
    }
}
