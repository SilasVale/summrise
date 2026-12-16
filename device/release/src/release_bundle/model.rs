//! The bundle argument and record model: `release_bundle/model.rs`.
//!
//! Split from `release_bundle.rs`: the definitions are unchanged and the parent
//! re-exports them, so every path stays as it was.

use super::*;

/// One recorded file: lowercase sha256 hex plus byte length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub sha256: String,
    pub bytes: u64,
}

impl Record {
    pub(super) fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("bytes".to_string(), Value::from(self.bytes));
        map.insert("sha256".to_string(), Value::String(self.sha256.clone()));
        Value::Object(map)
    }
}

/// Shared `stage`/`verify` arguments (the Python argparse namespace, minus paths already typed).
#[derive(Debug, Clone)]
pub struct BundleArgs {
    pub signer: PathBuf,
    pub out: PathBuf,
    pub version: String,
    pub channel: String,
    pub source_sha: String,
    pub mirror: String,
    pub launcher_pubkey: String,
    pub release_pubkey: String,
    pub min_version: String,
    pub release_source_root: PathBuf,
    pub expected_cli_sha256: Option<String>,
    /// Raw decimal text, mirroring Python's unbounded `int`: validity (positive integer) and
    /// comparison against the recorded length are decided on the decimal string, so absurd
    /// magnitudes refuse as a tooling mismatch instead of overflowing.
    pub expected_cli_bytes: Option<String>,
}

/// `stage`-only arguments.
#[derive(Debug, Clone)]
pub struct StageArgs {
    pub bundle: BundleArgs,
    /// Artifact inputs aligned with [`ROLES`].
    pub inputs: [PathBuf; 8],
    pub launcher_seed: PathBuf,
    pub release_seed: PathBuf,
}

/// `authority`-only arguments.
#[derive(Debug, Clone)]
pub struct AuthorityArgs {
    pub main: PathBuf,
    pub tag_receipt: PathBuf,
    pub ci: PathBuf,
    pub installer: PathBuf,
    pub inventory: PathBuf,
    pub source_sha: String,
    pub checkout_sha: String,
    pub tag: String,
    pub version: String,
    pub channel: String,
    pub installer_run_id: String,
    pub release_before: Option<PathBuf>,
    pub release_after: Option<PathBuf>,
    pub bundle: Option<PathBuf>,
}
