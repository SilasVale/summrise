//! The tokens file index: the checks a loaded `tokens.json` must pass before it is served.
//!
//! Split from `tokens.rs` (fourth cut). `index` turns the deserialized rows into the map the
//! store serves, normalizing what an older file may lack and refusing a file this build cannot
//! trust; `quarantine_and_start_empty` is the one way a refused file is reported. The small
//! predicates beside them are the file's invariants - constant-time hash comparison, ownership,
//! tool-name and hex shapes - and the store uses them too.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::auth::constant_time_eq;
use crate::workspace::WorkspaceId;

use super::{Token, TokenKind, MAX_NAME_CHARS, MAX_TOKENS, TOKEN_HEX_CHARS};

/// The records as a map by id, how many were dropped for naming unknown tools, whether an owner was
/// filled in or canonicalized and needs one rewrite, or why the file cannot be trusted.
///
/// The checks are the file's own invariants: an id and hash the console could have written, a kind
/// that agrees with the scope shape, a device and tools this build knows, and no duplicate id or
/// hash (two records with one hash would make revocation name an arbitrary one of them). A tool that
/// left the registry is not a corrupt file: that record cannot be used, so it is dropped, not the
/// whole list.
pub(crate) fn index(
    list: Vec<Token>,
    local: &WorkspaceId,
) -> Result<(BTreeMap<String, Token>, usize, bool), String> {
    let mut tokens = BTreeMap::new();
    let mut hashes = BTreeSet::new();
    let mut dropped = 0;
    let mut adopted = false;
    let mut per_owner: BTreeMap<String, usize> = BTreeMap::new();
    let local_hex = local.as_hex();
    for mut token in list {
        // An ownerless row is adopted into the workspace resolved for THIS load; a written owner is
        // canonicalized so an uppercase hand-edit cannot vanish from every lowercase lookup. A row
        // that already has a valid owner is never reclassified. The typed view is a placeholder
        // until a caller names its workspace: every `*_for` read re-types it, and authorization
        // compares owner_hex, never this cached value.
        let (owner_hex, changed) = match token.owner_hex.take() {
            None => (local_hex.clone(), true),
            Some(hex) => {
                let canonical = hex.to_ascii_lowercase();
                if !is_lower_hex_32(&canonical) {
                    return Err("an entry has an invalid owner workspace".to_owned());
                }
                (canonical.clone(), canonical != hex)
            }
        };
        token.owner_hex = Some(owner_hex);
        adopted |= changed;
        token.owner = *local;
        if !is_lower_hex_64(&token.id) {
            return Err("an entry's id is not 32 bytes of lowercase hex".to_owned());
        }
        if !is_lower_hex_64(&token.hash) {
            return Err("an entry's hash is not 32 bytes of lowercase hex".to_owned());
        }
        match &token.device_ids {
            Some(ids) => {
                let mut seen = BTreeSet::new();
                let unique = ids.iter().all(|id| seen.insert(id.clone()));
                if !token.device_id.is_empty()
                    || ids.is_empty()
                    || !unique
                    || ids.iter().any(|id| !is_lower_hex_64(id))
                {
                    return Err(
                        "an aggregate entry must carry a non-empty, unique list of device ids and an empty device_id"
                            .to_owned(),
                    );
                }
            }
            None => {
                if !is_lower_hex_64(&token.device_id) {
                    return Err(
                        "an entry names a device id that is not 32 bytes of lowercase hex"
                            .to_owned(),
                    );
                }
            }
        }
        // The scope shape is the fact that proves the door: a list of devices is the fleet token,
        // the single device is the machine token. A record written before the field existed gets
        // that inference, never a guess; a record whose written kind contradicts it is not served
        // at either door, because serving it at the derived one would make the file's own label lie.
        let inferred = if token.device_ids.is_some() {
            TokenKind::Fleet
        } else {
            TokenKind::Device
        };
        match token.kind {
            Some(kind) if kind != inferred => {
                return Err("an entry's kind does not match its device scope".to_owned());
            }
            Some(_) => {}
            None => token.kind = Some(inferred),
        }
        if token.name.trim().is_empty() || token.name.chars().count() > MAX_NAME_CHARS {
            return Err("an entry has an empty or overlong name".to_owned());
        }
        // The registry is not the universe at load. A plugin tool belongs to a device and is not in
        // this build's registry, so requiring a registry entry here would make a token that names
        // one disappear on the next console start. Only the wire shape is a file invariant; a tool
        // the device no longer advertises is refused by the device, not by a silent deletion.
        if token.tools.is_empty() || token.tools.iter().any(|tool| !is_tool_name(tool)) {
            dropped += 1;
            continue;
        }
        if !hashes.insert(token.hash.clone()) {
            return Err("the same hash appears twice".to_owned());
        }
        // The loaded value is what the file holds; memory starts out agreeing with it.
        token.saved_last_used_ms = token.last_used_ms;
        // The cap is per workspace: one file may hold a full local namespace and another
        // workspace's records without either workspace exceeding its own limit.
        *per_owner
            .entry(
                token
                    .owner_hex
                    .clone()
                    .expect("the owner was filled in above"),
            )
            .or_insert(0) += 1;
        if tokens.insert(token.id.clone(), token).is_some() {
            return Err("the same id appears twice".to_owned());
        }
    }
    if per_owner.values().any(|count| *count > MAX_TOKENS) {
        return Err("a workspace holds more tokens than this console can mint".to_owned());
    }
    Ok((tokens, dropped, adopted))
}

/// Quarantine `path` and say so once; the console then starts with no API tokens.
pub(crate) fn quarantine_and_start_empty(path: &Path, reason: &str) {
    let quarantined = crate::store::quarantine(path);
    eprintln!(
        "summrise-console: {} is unusable ({reason}); quarantined to {} and starting with no API \
         tokens",
        path.display(),
        quarantined
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "nothing".to_owned())
    );
}

/// Whether this record's hash is `hash`, compared over the whole hash in constant time.
pub(crate) fn same_hash(token: &Token, hash: &str) -> bool {
    constant_time_eq(token.hash.as_bytes(), hash.as_bytes())
}

/// Whether a row belongs to `workspace`. The canonical hex written on disk is the authority; the
/// typed `owner` on a loaded record is only a caller-facing view and is re-typed on every read.
pub(crate) fn owned_by(token: &Token, workspace: &WorkspaceId) -> bool {
    let hex = workspace.as_hex();
    token.owner_hex.as_deref() == Some(hex.as_str())
}

/// Whether `value` has the shape of an MCP tool name: `[A-Za-z0-9_.-]{1,64}` (spec §8.2).
///
/// The file's tool names are checked for this shape, never against the registry: a plugin tool is
/// not in this build's registry, and a record that names one is valid.
pub(crate) fn is_tool_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

/// Whether `value` is exactly 64 lowercase hex characters: the only shape this build writes.
pub(crate) fn is_lower_hex_64(value: &str) -> bool {
    value.len() == TOKEN_HEX_CHARS
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `value` is exactly 32 lowercase hex characters: a sixteen-byte workspace id.
pub(crate) fn is_lower_hex_32(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{device_id, draft, tempdir};
    use super::super::{hash_token, Tokens, MAX_TOKENS, TOKENS_FILE};

    use crate::workspace::Workspace;

    #[test]
    fn a_damaged_tokens_file_starts_with_no_tokens_and_keeps_its_bytes() {
        let data = tempdir("corrupt");
        let path = data.join(TOKENS_FILE);
        std::fs::write(&path, b"{ not a tokens file").expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("the console still starts");

        assert!(tokens.list().is_empty());
        assert!(!path.exists(), "the damaged file is out of the way");
        assert!(
            data.join("tokens.json.bad").exists(),
            "the bytes are kept as evidence"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_record_with_a_bad_hash_quarantines_the_whole_file() {
        let data = tempdir("untrusted-hash");
        let path = data.join(TOKENS_FILE);
        let bad = serde_json::json!([{
            "id": "ab".repeat(32),
            "name": "laptop",
            "device_id": "ab".repeat(32),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": "zz",
        }]);
        std::fs::write(&path, bad.to_string()).expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("the console still starts");

        assert!(tokens.list().is_empty(), "no record is served");
        assert!(!path.exists(), "the file is out of the way");
        assert!(
            data.join("tokens.json.bad").exists(),
            "the bytes are kept as evidence"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_record_with_a_malformed_tool_name_is_dropped_alone() {
        let data = tempdir("registry-drift");
        let path = data.join(TOKENS_FILE);
        let valid = serde_json::json!([{
            "id": "aa".repeat(32),
            "name": "keep",
            "device_id": "ab".repeat(32),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 2_000,
            "hash": "11".repeat(32),
        }, {
            "id": "bb".repeat(32),
            "name": "drop",
            "device_id": "ab".repeat(32),
            "tools": ["not a tool name"],
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": "22".repeat(32),
        }]);
        std::fs::write(&path, valid.to_string()).expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("the console still starts");

        assert_eq!(tokens.list().len(), 1, "only the valid record is served");
        assert_eq!(tokens.list()[0].name, "keep");
        assert!(path.exists(), "a malformed record is not file corruption");
        assert!(
            !data.join("tokens.json.bad").exists(),
            "nothing is quarantined"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_file_over_the_cap_is_quarantined() {
        let data = tempdir("over-cap");
        let path = data.join(TOKENS_FILE);
        let list: Vec<serde_json::Value> = (0..MAX_TOKENS + 1)
            .map(|index| {
                serde_json::json!({
                    "id": format!("{index:064x}"),
                    "name": format!("token-{index}"),
                    "device_id": device_id(),
                    "tools": ["files.read"],
                    "allow_destructive": false,
                    "created_at_ms": 1_000,
                    "hash": format!("{:064x}", index + 10_000),
                })
            })
            .collect();
        std::fs::write(&path, serde_json::json!(list).to_string()).expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("the console still starts");

        assert!(tokens.list().is_empty());
        assert!(data.join("tokens.json.bad").exists());
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_leftover_temporary_file_does_not_replace_the_store() {
        let data = tempdir("leftover");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (meta, plaintext) = tokens
            .create(
                draft("laptop", &device_id(), &["files.read"]),
                |_| true,
                1_000,
            )
            .expect("a valid token");
        std::fs::write(data.join("tokens.json.tmp"), b"{ half a write")
            .expect("the leftover is written");

        let reloaded = Tokens::load(&data).expect("the complete file is readable");

        assert_eq!(
            reloaded
                .find_by_hash(&hash_token(&plaintext))
                .map(|token| token.id),
            Some(meta.id),
            "the complete file is what loads, not the leftover"
        );
        assert!(
            data.join("tokens.json.tmp").exists(),
            "the leftover is not the store and is not silently promoted"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn an_old_token_file_is_adopted_into_the_local_workspace() {
        let data = tempdir("legacy-owner");
        let path = data.join(TOKENS_FILE);
        let local = Workspace::local(&data)
            .expect("the local workspace is persisted first")
            .id;
        let foreign = Workspace::fixture(9).id;
        let old = serde_json::json!([{
            "id": "aa".repeat(32),
            "name": "legacy",
            "device_id": device_id(),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": "11".repeat(32),
        }, {
            "id": "bb".repeat(32),
            "name": "uppercase-owner",
            "device_id": device_id(),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 2_000,
            "hash": "22".repeat(32),
            "owner_hex": local.as_hex().to_ascii_uppercase(),
        }, {
            "id": "cc".repeat(32),
            "name": "foreign",
            "device_id": device_id(),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 3_000,
            "hash": "33".repeat(32),
            "owner_hex": foreign.as_hex(),
        }]);
        std::fs::write(&path, old.to_string()).expect("the legacy fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("an old file still loads");
        assert_eq!(
            tokens.list().len(),
            2,
            "the local view holds only local rows"
        );
        assert_eq!(tokens.list_for(&local).len(), 2);
        assert_eq!(
            tokens.list_for(&foreign).len(),
            1,
            "no foreign row is dropped"
        );

        let legacy = tokens
            .find_by_hash_for(&"11".repeat(32), &local)
            .expect("the ownerless row is served locally");
        assert_eq!(legacy.owner, local, "the adopted row carries the local id");
        assert_eq!(
            legacy.owner_hex.as_deref().map(str::to_owned),
            Some(local.as_hex()),
            "the adoption is persisted as lowercase hex"
        );
        let upper = tokens
            .find_by_hash_for(&"22".repeat(32), &local)
            .expect("an uppercase owner is canonicalized, not discarded");
        assert_eq!(
            upper.owner_hex.as_deref().map(str::to_owned),
            Some(local.as_hex())
        );

        let bytes = std::fs::read(&path).expect("the rewritten file is readable");
        let text = String::from_utf8(bytes.clone()).expect("the file is UTF-8");
        assert!(
            text.contains(&format!("\"owner_hex\":\"{}\"", local.as_hex())),
            "the owner is written once at load: {text}"
        );
        assert!(
            !text.contains("\"owner_hex\":null"),
            "no ownerless row survives"
        );
        assert!(
            !data.join("tokens.json.bak").exists(),
            "adoption creates no backup of an ownerless list"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the rewritten file stays private");
        }

        let second = Tokens::load(&data).expect("a second load is a no-op");
        assert_eq!(
            std::fs::read(&path).expect("the file is readable"),
            bytes,
            "adoption happens once, not on every load"
        );
        assert!(second.find_by_hash_for(&"33".repeat(32), &local).is_none());
        assert_eq!(
            second
                .find_by_hash_for(&"33".repeat(32), &foreign)
                .map(|token| token.name),
            Some("foreign".to_owned()),
            "the foreign row is preserved for its own workspace"
        );
        std::fs::remove_dir_all(&data).ok();
    }
}
