//! The token record: what the store persists and what the operator list may see.
//!
//! [`Token`] is the stored row (its secret is only ever carried as a hash), [`TokenMeta`] is
//! the public projection a list carries, and [`TokenKind`] is the door a row opens.

use serde::{Deserialize, Serialize};

use crate::workspace::{Role, WorkspaceId};

/// Which MCP door a token opens.
///
/// A device token is the bearer at `/mcp/<device_id>`; a fleet token (the aggregate) is the bearer
/// at `/mcp/all`. The record's scope already proves which it is — a fleet token names its devices in
/// `device_ids`, a device token names one in `device_id` — but the page and the 401 must not have to
/// re-derive the door from that shape, so the kind is written down and carried in the metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenKind {
    /// One machine, at `/mcp/<device_id>`.
    Device,
    /// A recorded list of machines, at `/mcp/all`.
    Fleet,
}

/// One token as it is stored: the public facts plus the hash of the secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Token {
    /// The record's id, from the OS CSPRNG. Revocation names it; it is not a credential.
    pub id: String,
    /// The operator's label for the token.
    pub name: String,
    /// The endpoint this token opens. A file written before the field existed has no value; the
    /// loader fills it from the scope shape, which is the only fact that can prove it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<TokenKind>,
    /// The one device the token may reach; empty on an aggregate token.
    pub device_id: String,
    /// The devices an aggregate token may reach; absent on a device token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_ids: Option<Vec<String>>,
    /// The registry tools the minted grant may name.
    pub tools: Vec<String>,
    /// The operator's signed consent to destructive tools under this token.
    pub allow_destructive: bool,
    /// When the token was created, in Unix milliseconds.
    pub created_at_ms: u64,
    /// When the token stops being a credential, in Unix milliseconds; absent means it never does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    /// When the token last authenticated an MCP call, in Unix milliseconds; absent until it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_ms: Option<u64>,
    /// The value in the file right now: the memory fact may be newer while the save window is open.
    /// It is not a second fact to serialize — the file's own `last_used_ms` is what this mirrors.
    #[serde(skip)]
    pub(crate) saved_last_used_ms: Option<u64>,
    /// The workspace this bearer belongs to. The typed view is rebuilt for the caller by every
    /// `*_for` read; the authoritative on-disk fact is `owner_hex`, which is what authorization
    /// compares. Missing from the JSON shape: a workspace id is never served to a caller.
    #[serde(skip, default = "WorkspaceId::mint")]
    pub(crate) owner: WorkspaceId,
    /// The owner persisted as canonical lowercase hex. An ownerless file from before this change
    /// adopts the local workspace once at load; an uppercase hand-edit is canonicalized then too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) owner_hex: Option<String>,
    /// SHA-256 of the token, 64 lowercase hex. The plaintext is never stored.
    pub hash: String,
    /// The workspace grant epoch this token was minted under.
    ///
    /// Absent on a row written before the field existed: that is a legacy token, admitted as
    /// before (the rolling-upgrade read), never read as stale. A row that carries an epoch is
    /// refused once the workspace has moved past it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_epoch: Option<u64>,
    /// The role this bearer acts under. Absent on a row written before roles existed: it keeps
    /// today's behavior (admitted as before), never read as a downgrade or a refusal. A row that
    /// carries a role is held to it - a member token may not call a service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) role: Option<Role>,
}

impl Token {
    /// The door this record opens.
    ///
    /// A loaded record has been normalized by [`index`], so the fallback is only for a record this
    /// build did not load. It still reads the scope shape, never a guess: a list of devices is the
    /// fleet door, the single device is the machine door.
    pub(crate) fn kind(&self) -> TokenKind {
        self.kind.unwrap_or(if self.device_ids.is_some() {
            TokenKind::Fleet
        } else {
            TokenKind::Device
        })
    }

    /// The public facts, without the hash: what a list may carry.
    pub(crate) fn meta(&self) -> TokenMeta {
        TokenMeta {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: self.kind(),
            device_id: self.device_id.clone(),
            device_ids: self.device_ids.clone(),
            tools: self.tools.clone(),
            allow_destructive: self.allow_destructive,
            role: self.role,
            created_at_ms: self.created_at_ms,
            expires_at_ms: self.expires_at_ms,
            last_used_ms: self.last_used_ms,
            owner: self.owner,
        }
    }
}

/// One token as the operator's list sees it: never the hash, never the secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TokenMeta {
    pub id: String,
    pub name: String,
    /// The door this token opens: `/mcp/all` for a fleet token, `/mcp/<device_id>` for a device.
    pub kind: TokenKind,
    pub device_id: String,
    /// The devices an aggregate token may reach; absent on a device token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_ids: Option<Vec<String>>,
    pub tools: Vec<String>,
    pub allow_destructive: bool,
    /// The role claim of the record this mints. `None` is the legacy shape a test or an old
    /// caller produces: the record carries no claim and is admitted exactly as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) role: Option<Role>,
    pub created_at_ms: u64,
    /// When the token stops being a credential, in Unix milliseconds; absent means it never does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    /// When the token last authenticated an MCP call, in Unix milliseconds; absent until it does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_ms: Option<u64>,
    /// The workspace that owns this row. Never serialized: the list carries no workspace id.
    #[serde(skip)]
    pub(crate) owner: WorkspaceId,
}

#[cfg(test)]
mod tests {
    use super::super::tests::{aggregate, device_id, draft, other_device, tempdir};
    use super::super::{Tokens, TOKENS_FILE};
    use super::*;

    /// The metadata names the door, and the file writes it down: a list that had to re-derive the
    /// kind from the scope shape would be the same inference the 401 is not allowed to guess.
    #[test]
    fn a_token_records_the_door_it_opens() {
        let data = tempdir("kind");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (device, _) = tokens
            .create(
                draft("machine", &device_id(), &["files.read"]),
                |_| true,
                1_000,
            )
            .expect("a device token is mintable");
        let (fleet, _) = tokens
            .create(aggregate(&[&device_id()]), |_| true, 2_000)
            .expect("a fleet token is mintable");

        assert_eq!(device.kind, TokenKind::Device);
        assert_eq!(fleet.kind, TokenKind::Fleet);
        let text = std::fs::read_to_string(data.join(TOKENS_FILE)).expect("the file is readable");
        assert!(
            text.contains("\"kind\":\"device\""),
            "the device door is written: {text}"
        );
        assert!(
            text.contains("\"kind\":\"fleet\""),
            "the fleet door is written: {text}"
        );

        let reloaded = Tokens::load(&data).expect("the store reloads");
        let listed = reloaded.list();
        let machine = listed
            .iter()
            .find(|entry| entry.id == device.id)
            .expect("the device token reloads");
        let all = listed
            .iter()
            .find(|entry| entry.id == fleet.id)
            .expect("the fleet token reloads");
        assert_eq!(machine.kind, TokenKind::Device);
        assert_eq!(all.kind, TokenKind::Fleet);
        std::fs::remove_dir_all(&data).ok();
    }

    /// A file this build wrote before the field existed loads: its scope shape is the only fact
    /// that can prove the door, and the list reads it rather than labelling the token unknown.
    #[test]
    fn an_old_file_without_a_kind_is_read_by_its_scope() {
        let data = tempdir("kind-old-file");
        let path = data.join(TOKENS_FILE);
        let old = serde_json::json!([{
            "id": "aa".repeat(32),
            "name": "one-machine",
            "device_id": device_id(),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": "11".repeat(32),
        }, {
            "id": "bb".repeat(32),
            "name": "the-fleet",
            "device_id": "",
            "device_ids": [device_id(), other_device()],
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 2_000,
            "hash": "22".repeat(32),
        }]);
        std::fs::write(&path, old.to_string()).expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("an old file still loads");
        let listed = tokens.list();
        let machine = listed
            .iter()
            .find(|entry| entry.name == "one-machine")
            .expect("the device token is served");
        let fleet = listed
            .iter()
            .find(|entry| entry.name == "the-fleet")
            .expect("the fleet token is served");
        assert_eq!(
            machine.kind,
            TokenKind::Device,
            "one device is the machine door"
        );
        assert_eq!(
            fleet.kind,
            TokenKind::Fleet,
            "a device list is the fleet door"
        );
        assert!(
            path.exists(),
            "a file from before the field is not quarantined"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A written kind that contradicts the scope cannot be served: one of the two doors would then
    /// be a lie. The file is quarantined, and the console starts with no tokens, as with any record
    /// shape this build cannot trust.
    #[test]
    fn a_kind_that_contradicts_the_scope_quarantines_the_file() {
        let data = tempdir("kind-mismatch");
        let path = data.join(TOKENS_FILE);
        let bad = serde_json::json!([{
            "id": "aa".repeat(32),
            "name": "lying",
            "kind": "fleet",
            "device_id": device_id(),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": "11".repeat(32),
        }]);
        std::fs::write(&path, bad.to_string()).expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("the console still starts");

        assert!(
            tokens.list().is_empty(),
            "no token is served at either door"
        );
        assert!(!path.exists(), "the file is out of the way");
        assert!(
            data.join("tokens.json.bad").exists(),
            "the bytes are kept as evidence"
        );
        std::fs::remove_dir_all(&data).ok();
    }
}
