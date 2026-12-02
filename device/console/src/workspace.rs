//! The single operator's local workspace identity.
//!
//! Everything the console serves belongs to one persisted workspace id. A request's `Principal`
//! carries the id derived from its verified credential, and `owns` is the one check every server
//! entry will use before naming a device, code, token, capture, stream, audit row or MCP target.
//!
//! The id is sixteen bytes from the same OS CSPRNG that mints sessions, codes and device tokens —
//! not an email, a hostname or a self-reported claim. It is written once to `<data>/workspace.json`
//! with no backup (a backup would keep a signed-out identity alive) and is adopted by every server
//! entry from then on.

use std::fmt;
use std::fs;
use std::path::Path;

use crate::config::StartupError;

/// The one file that holds the local workspace id.
const WORKSPACE_FILE: &str = "workspace.json";

/// Sixteen random bytes naming one workspace.
///
/// `Copy + Eq` so a principal can compare its workspace with a resource owner without borrowing
/// through a request's lifetime; the bytes are opaque and are only ever put on the wire as hex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WorkspaceId([u8; 16]);

impl WorkspaceId {
    /// Mint a fresh id from the console's OS CSPRNG, truncated to sixteen bytes.
    ///
    /// `random_32` is the same generator sessions, login codes and device tokens use, so this adds
    /// no second RNG stack and no new dependency.
    pub(crate) fn mint() -> Self {
        let bytes = crate::auth::random_32();
        let mut id = [0u8; 16];
        id.copy_from_slice(&bytes[..16]);
        Self(id)
    }

    /// Lowercase hex, no prefix: the form stored on disk and written into denial reports.
    pub(crate) fn as_hex(&self) -> String {
        crate::hex::encode(&self.0)
    }

    /// Read exactly sixteen bytes back out of the stored hex form.
    fn from_hex(text: &str) -> Option<Self> {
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

/// The on-disk shape of `workspace.json`.
///
/// The id is hex rather than a JSON byte array so the file reads the same as the workspace fields
/// written into sessions, codes, devices and tokens by the ownership tasks that follow.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredWorkspace {
    id: String,
    name: String,
}

/// The operator's one local workspace: a stable id and a human label.
#[derive(Clone, Debug)]
pub(crate) struct Workspace {
    pub(crate) id: WorkspaceId,
    pub(crate) name: String,
}

impl Workspace {
    /// Load the local workspace, minting and persisting it on a first start.
    ///
    /// An existing file must decode to exactly sixteen bytes. If it cannot be read or validated it
    /// is moved aside through `store::quarantine` (keeping the bytes as evidence) and a fresh id is
    /// minted; a damaged file must not stop a process that does not need it, nor leave an id nobody
    /// can verify. The replacement goes through `write_json_atomic_without_backup`, which pins 0600
    /// on Unix and leaves no `.bak`.
    pub(crate) fn local(data: &Path) -> Result<Workspace, StartupError> {
        crate::store::create_data_dir(data).map_err(|source| StartupError::DataDirectory {
            path: data.to_path_buf(),
            source,
        })?;
        let path = data.join(WORKSPACE_FILE);

        if path.exists() {
            if let Some(workspace) = load_existing(&path) {
                return Ok(workspace);
            }
            let _ = crate::store::quarantine(&path);
        }

        let workspace = Workspace {
            id: WorkspaceId::mint(),
            name: "Local".to_owned(),
        };
        persist(&path, &workspace).map_err(|source| StartupError::Registry {
            path: path.clone(),
            reason: format!("cannot write the local workspace id: {source}"),
        })?;
        Ok(workspace)
    }

    /// A deterministic workspace for the ownership tests; never used to mint a real identity.
    #[cfg(test)]
    pub(crate) fn fixture(seed: u8) -> Workspace {
        Workspace {
            id: WorkspaceId([seed; 16]),
            name: format!("fixture-{seed}"),
        }
    }
}

/// Read a workspace that is already on disk, rejecting anything that is not a valid sixteen-byte id.
fn load_existing(path: &Path) -> Option<Workspace> {
    let bytes = fs::read(path).ok()?;
    let stored: StoredWorkspace = serde_json::from_slice(&bytes).ok()?;
    Some(Workspace {
        id: WorkspaceId::from_hex(&stored.id)?,
        name: stored.name,
    })
}

/// Persist the id atomically, with no backup copy of a signed-out identity.
fn persist(path: &Path, workspace: &Workspace) -> std::io::Result<()> {
    crate::store::write_json_atomic_without_backup(
        path,
        &StoredWorkspace {
            id: workspace.id.as_hex(),
            name: workspace.name.clone(),
        },
    )
}

/// The verified identity a request carries, never taken from its body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Principal {
    pub(crate) workspace: WorkspaceId,
}

/// The one ownership check shared by every server entry.
pub(crate) fn owns(principal: &Principal, owner: &WorkspaceId) -> bool {
    principal.workspace == *owner
}

/// Wire codes for a cross-workspace refusal. A refusal never names the other workspace's id.
pub(crate) const WS_DEVICE_DENIED: &str = "workspace_device_denied";
pub(crate) const WS_CODE_DENIED: &str = "workspace_code_denied";
pub(crate) const WS_TOKEN_DENIED: &str = "workspace_token_denied";
pub(crate) const WS_CAPTURE_DENIED: &str = "workspace_capture_denied";
pub(crate) const WS_STREAM_DENIED: &str = "workspace_stream_denied";
pub(crate) const WS_MCP_DENIED: &str = "workspace_mcp_denied";
pub(crate) const WS_AUDIT_DENIED: &str = "workspace_audit_denied";

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn tempdir(tag: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("summrise-ws-{}-{}", std::process::id(), tag));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir");
        path
    }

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
    fn local_workspace_is_persisted_once_0600_and_survives_reload() {
        let data = tempdir("persist");
        let first = Workspace::local(&data).expect("a first start mints");
        let file = data.join("workspace.json");
        assert!(file.is_file(), "the id lives in workspace.json");
        assert!(
            !data.join("workspace.json.bak").exists(),
            "no .bak is created"
        );

        let raw = fs::read_to_string(&file).expect("the file is readable");
        let stored: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");
        assert!(
            stored.get("id").and_then(|value| value.as_str()).is_some(),
            "the id is stored as a hex string"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).expect("metadata").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "the id file is private to its owner");
        }

        let second = Workspace::local(&data).expect("a second start loads");
        assert_eq!(second.id, first.id, "a second local() returns the same id");
        assert_eq!(second.name, first.name, "and the same name");
        fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_malformed_workspace_file_is_quarantined_and_reminted() {
        let data = tempdir("malformed");
        let file = data.join("workspace.json");
        fs::write(&file, b"{ this is not json").expect("a malformed file");

        let ws = Workspace::local(&data).expect("a malformed file does not stop startup");
        assert!(
            data.join("workspace.json.bad").is_file(),
            "the unreadable file is kept as evidence"
        );
        assert!(
            !fs::read(&file).expect("a fresh file exists").is_empty(),
            "a fresh workspace.json is written"
        );
        assert_eq!(ws.id.as_hex().len(), 32, "the new id is sixteen bytes");
        assert!(
            !data.join("workspace.json.bak").exists(),
            "no .bak is created"
        );
        assert_eq!(
            Workspace::local(&data).expect("reload").id,
            ws.id,
            "the reminted id is stable on reload"
        );

        // A syntactically valid file whose id is not sixteen bytes is malformed too.
        fs::write(&file, br#"{"id":"00","name":"Local"}"#).expect("a short id");
        let ws2 = Workspace::local(&data).expect("a short id does not stop startup");
        assert_ne!(ws2.id, ws.id, "the bad id is replaced, not adopted");
        assert_eq!(
            ws2.id.as_hex().len(),
            32,
            "the replacement is sixteen bytes"
        );
        assert!(!data.join("workspace.json.bak").exists(), "still no .bak");
        fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn two_fixture_workspaces_never_own_each_other() {
        let a = Workspace::fixture(1);
        let b = Workspace::fixture(2);
        assert_ne!(a.id, b.id, "different seeds make different workspaces");
        assert_eq!(Workspace::fixture(1).id, a.id, "a fixture is deterministic");

        assert!(owns(&Principal { workspace: a.id }, &a.id), "A owns A");
        assert!(owns(&Principal { workspace: b.id }, &b.id), "B owns B");
        assert!(
            !owns(&Principal { workspace: a.id }, &b.id),
            "A never owns B"
        );
        assert!(
            !owns(&Principal { workspace: b.id }, &a.id),
            "B never owns A"
        );
    }

    #[test]
    fn legacy_missing_file_mints_exactly_one_id() {
        let data = tempdir("legacy");
        assert!(!data.join("workspace.json").exists(), "a first start");

        let ws = Workspace::local(&data).expect("one id is minted");
        let entries: Vec<_> = fs::read_dir(&data)
            .expect("the data dir")
            .filter_map(Result::ok)
            .collect();
        assert_eq!(entries.len(), 1, "only workspace.json is created");
        assert_eq!(
            entries[0].file_name().to_str(),
            Some("workspace.json"),
            "and it has the expected name"
        );
        assert_eq!(ws.id.as_hex().len(), 32, "that one id is sixteen bytes");

        let again = Workspace::local(&data).expect("a second start");
        assert_eq!(again.id, ws.id, "a second start does not mint another id");
        assert_eq!(
            fs::read_dir(&data).expect("the data dir").count(),
            1,
            "still only one file, no backup and no leftover temp"
        );
        fs::remove_dir_all(&data).ok();
    }
}
