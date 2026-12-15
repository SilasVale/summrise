//! The workspace data model: the identity bytes that name a workspace and a principal, the
//! shapes persisted in `workspace.json`, and the trust profile that decides whether a call is
//! admitted. Extracted from `workspace.rs`; the `Workspace` aggregate that loads and owns these
//! shapes stays there.

use std::fmt;

use super::Role;

/// Sixteen random bytes naming one workspace.
///
/// `Copy + Eq` so a principal can compare its workspace with a resource owner without borrowing
/// through a request's lifetime; the bytes are opaque and are only ever put on the wire as hex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkspaceId([u8; 16]);

impl WorkspaceId {
    /// A deterministic id for the ownership fixtures; never used to mint a real identity.
    pub const fn from_seed(seed: u8) -> Self {
        Self([seed; 16])
    }

    /// Mint a fresh id from the console's OS CSPRNG, truncated to sixteen bytes.
    ///
    /// `random_32` is the same generator sessions, login codes and device tokens use, so this adds
    /// no second RNG stack and no new dependency.
    pub fn mint() -> Self {
        let bytes = crate::auth::random_32();
        let mut id = [0u8; 16];
        id.copy_from_slice(&bytes[..16]);
        Self(id)
    }

    /// Lowercase hex, no prefix: the form stored on disk and written into denial reports.
    pub fn as_hex(&self) -> String {
        crate::hex::encode(&self.0)
    }

    /// Read exactly sixteen bytes back out of the stored hex form.
    pub fn from_hex(text: &str) -> Option<Self> {
        let bytes = crate::hex::decode_bytes(text)?;
        let id: [u8; 16] = bytes.try_into().ok()?;
        Some(Self(id))
    }
}

impl fmt::Display for WorkspaceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_hex())
    }
}

/// Sixteen bytes naming one principal inside a workspace.
///
/// The owner is the reserved all-zero id, so a session written before principals existed maps to it
/// without a mint-on-load write. A joined principal gets random non-zero bytes. The id is opaque:
/// it is never derived from an email, a device id or a request header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrincipalId([u8; 16]);

impl PrincipalId {
    /// The workspace owner, the principal every legacy session and edge identity resolves to.
    pub const OWNER: Self = Self([0u8; 16]);

    /// Mint a fresh, non-zero id from the same CSPRNG that names workspaces and sessions.
    pub fn mint() -> Self {
        loop {
            let bytes = crate::auth::random_32();
            let mut id = [0u8; 16];
            id.copy_from_slice(&bytes[..16]);
            if id != [0u8; 16] {
                return Self(id);
            }
        }
    }

    /// Lowercase hex, the form stored in a member row and a session row.
    pub fn as_hex(&self) -> String {
        crate::hex::encode(&self.0)
    }

    /// Read a stored id. Any length or digit outside 32 hex characters is refused whole; case is
    /// canonicalised so a hand-edited uppercase row is not silently orphaned.
    pub fn from_hex(text: &str) -> Option<Self> {
        if text.len() != 32
            || !text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        let bytes = crate::hex::decode_bytes(&text.to_ascii_lowercase())?;
        let id: [u8; 16] = bytes.try_into().ok()?;
        Some(Self(id))
    }

    /// Whether this is the reserved owner id.
    pub fn is_owner(self) -> bool {
        self == Self::OWNER
    }
}

impl fmt::Display for PrincipalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_hex())
    }
}

impl serde::Serialize for PrincipalId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_hex())
    }
}

impl<'de> serde::Deserialize<'de> for PrincipalId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::from_hex(&text)
            .ok_or_else(|| serde::de::Error::custom("a principal id is 32 hex characters"))
    }
}

/// One persisted member of the workspace.
///
/// `label` is display-only and never an authority: role changes and revocations key on the id.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Member {
    pub principal: PrincipalId,
    pub role: Role,
    pub joined_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// The on-disk shape of `workspace.json`.
///
/// The id is hex rather than a JSON byte array so the file reads the same as the workspace fields
/// written into sessions, codes, devices and tokens by the ownership tasks that follow.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct StoredWorkspace {
    pub id: String,
    pub name: String,
    /// The profile an admin set explicitly. Absent means the principal-count default applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<WorkspacePolicy>,
    /// How many distinct principals have joined this workspace. One is the single-owner start.
    #[serde(default = "one_principal")]
    pub principals: usize,
    /// Device ids an admin has explicitly granted to workspace members. Strict requires one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub granted: Vec<String>,
    /// The grant epoch: a revocation counter every token and grant is minted under.
    ///
    /// Absent in a file written before the field existed, and read as the first epoch: that is the
    /// same rolling-upgrade read as a token row without its own epoch.
    #[serde(default = "one_epoch")]
    pub grant_epoch: u64,
    /// The member list. Absent in a file written before principals existed: one owner admin.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<Member>,
    /// Service-level grants: an admin's ACL over the same-workspace default. Absent in a file
    /// written before the field existed, which reads as no ACL.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub service_grants: Vec<ServiceGrant>,
    /// Explicit cross-workspace shares. Absent in an old file, which reads as none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shares: Vec<StoredShare>,
    /// The mesh broker record provisioned to enrolled devices. Absent in a file written before
    /// phase 2b, and an older console ignores it on read (serde default) but drops it on its next
    /// write - the rollback runbook keeps a copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<StoredMesh>,
    /// The hub's own node id when this workspace is hosted by a hub (hub-role `workspace.hub`).
    /// Absent in a console store; M4/M6 migration or `--designate-hub` sets it before a hub opens
    /// the store. Additive and ignored by older console readers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub: Option<String>,
}

/// The mesh broker record on disk: where the broker is and which keys it may prove.
///
/// It is the workspace's provisioning source - an admin writes it once and every enrolled
/// device receives it - so it is stored beside the id rather than in each device's file. The
/// pins are public keys, not secrets. The record still carries no insecure escape: a public
/// plaintext broker cannot be written.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredMesh {
    /// The broker's origin, canonicalised when the record was written.
    pub broker: String,
    /// The keys a client trusts, in trust order: the current one, and the rotation one.
    #[serde(default)]
    pub pins: Vec<String>,
}

fn one_principal() -> usize {
    1
}

fn one_epoch() -> u64 {
    1
}

/// One service an admin has explicitly allowed on one device: the ACL that narrows the
/// same-workspace default under `strict`.
///
/// The service is a validated name from the protocol crate, stored as its string form so the
/// workspace file stays plain JSON; the route parses it before a row exists.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ServiceGrant {
    pub device_id: String,
    pub service: String,
}

/// The on-disk shape of a share: the peer is hex, like every workspace id in a stored row.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct StoredShare {
    pub id: String,
    pub peer: String,
    pub device_id: String,
    pub service: String,
}

/// One explicit cross-workspace share: one service of one device of this workspace, for one peer
/// workspace.
///
/// It is the only way a foreign caller is admitted. It is recorded and revoked by an admin (each
/// write is one audit row), persisted with the workspace, and never returned on the wire with its
/// peer id: a refusal names no foreign workspace and no node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Share {
    pub id: String,
    pub peer: WorkspaceId,
    pub device_id: String,
    pub service: String,
}

/// The workspace's trust profile.
///
/// `Open` is the Tailscale-style single-owner default: every member of the workspace may call
/// every service in it. `Strict` is the multi-principal default: a call needs an explicit grant
/// recorded in the workspace. Cross-workspace calls are refused under both, and the calling
/// credential's own allow-list narrows either profile - a profile never widens a token.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspacePolicy {
    /// Same-workspace members are callable by default.
    #[default]
    Open,
    /// Same-workspace members need an explicit grant.
    Strict,
}

impl WorkspacePolicy {
    /// The default profile for a workspace with `principals` principals.
    ///
    /// Computed at read time from the persisted principal count (never inferred from a request):
    /// one principal is a single-owner workspace, so `Open`; more than one is `Strict`. An admin's
    /// explicit choice is persisted and wins over this, so a workspace never silently changes
    /// profile once someone has set one.
    pub fn default_for(principals: usize) -> Self {
        if principals <= 1 {
            Self::Open
        } else {
            Self::Strict
        }
    }

    /// Whether the profile admits a same-workspace call.
    ///
    /// `explicit_grant` is the workspace's recorded grant for the target, not the caller's claim.
    /// A cross-workspace target is refused whatever the profile and whatever the grant.
    pub fn permits(self, same_workspace: bool, explicit_grant: bool) -> bool {
        same_workspace && (matches!(self, Self::Open) || explicit_grant)
    }

    /// The lowercase name stored on disk and written in an audit row.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Strict => "strict",
        }
    }
}

/// The one call decision, in the order the layers apply.
///
/// 1. the workspace boundary (`same_workspace`): tenancy is the outer rule in both profiles;
/// 2. the workspace profile: `Open` needs nothing more, `Strict` needs an explicit grant;
/// 3. the credential's own allow-list: it narrows in both profiles and can never widen one.
pub fn permits_call(
    policy: WorkspacePolicy,
    same_workspace: bool,
    explicit_grant: bool,
    credential_allows: bool,
) -> bool {
    credential_allows && policy.permits(same_workspace, explicit_grant)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minted_id_is_random_stable_and_hex() {
        let a = WorkspaceId::mint();
        let b = WorkspaceId::mint();
        assert_ne!(a, b, "two mints are independent random values");

        let hex = a.as_hex();
        assert_eq!(
            hex.len(),
            32,
            "sixteen bytes encode to thirty-two hex digits"
        );
        assert!(
            hex.chars().all(|c| c.is_ascii_hexdigit()),
            "the id is plain lowercase hex"
        );
        assert_eq!(a.as_hex(), hex, "the encoding is stable");
        assert_eq!(a.to_string(), hex, "Display is the hex form");
        let copy = a;
        assert_eq!(copy, a, "WorkspaceId is Copy + Eq");
    }

    #[test]
    fn the_default_profile_follows_the_principal_count() {
        assert_eq!(
            WorkspacePolicy::default_for(1),
            WorkspacePolicy::Open,
            "a single-owner workspace is open"
        );
        assert_eq!(
            WorkspacePolicy::default_for(2),
            WorkspacePolicy::Strict,
            "a workspace with a second principal is strict"
        );
        assert_eq!(
            WorkspacePolicy::default_for(0),
            WorkspacePolicy::Open,
            "an empty workspace has no second principal to protect"
        );
    }

    #[test]
    fn open_admits_a_same_workspace_member_and_strict_needs_a_grant() {
        assert!(
            WorkspacePolicy::Open.permits(true, false),
            "open: same workspace, no grant needed"
        );
        assert!(
            !WorkspacePolicy::Strict.permits(true, false),
            "strict: same workspace is not enough without a grant"
        );
        assert!(
            WorkspacePolicy::Strict.permits(true, true),
            "strict: an explicit grant admits the call"
        );
    }

    #[test]
    fn cross_workspace_is_refused_in_both_profiles_even_with_a_grant() {
        for policy in [WorkspacePolicy::Open, WorkspacePolicy::Strict] {
            assert!(
                !policy.permits(false, false),
                "{policy:?}: another workspace is never admitted"
            );
            assert!(
                !policy.permits(false, true),
                "{policy:?}: a grant does not cross the workspace boundary"
            );
        }
    }

    #[test]
    fn the_token_allow_list_narrows_both_profiles_and_never_widens_one() {
        for policy in [WorkspacePolicy::Open, WorkspacePolicy::Strict] {
            assert!(
                !permits_call(policy, true, true, false),
                "{policy:?}: a target outside the token's own list is refused"
            );
            assert!(
                permits_call(policy, true, true, true),
                "{policy:?}: the token list cannot add a rule, only remove targets"
            );
        }
    }
}
