//! Byte-compatible Rust port of `scripts/stage-release-bundle.py` (py Slice-3, DECISION-1
//! route A): the `--signer` subprocess path and its argv contract are retained verbatim, so a
//! bundle staged by the Python helper verifies here and vice versa. Error strings are the
//! Python `ValueError` messages; the bin front-end adds the `release-bundle: ` prefix and maps
//! every business failure to exit 1 (argparse-shaped usage errors stay exit 2 in the bin).
//!
//! Two seams are deliberately preserved from the Python reader: the recorded-tooling comparison
//! runs before the first signer call, and a signer without `verify-document` is therefore
//! refused by name (as a mismatched CLI pin, or at the `verify-document` call when its own
//! bytes are the recorded ones).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// The five artifact roles, in the Python layout order.
pub const ROLES: [&str; 5] = ["launch", "device", "console", "shell", "setup"];
/// Release sources whose bytes decide what the verifier accepts (Python `RELEASE_SOURCE_FILES`).
pub const RELEASE_SOURCE_FILES: [&str; 5] = [
    "src/verify.rs",
    "src/lib.rs",
    "src/document.rs",
    "src/bin/summrise-release.rs",
    "tests/cli.rs",
];

pub const INVENTORY: &str = "inventory.json";
pub const INVENTORY_SIG: &str = "inventory.sidecar.json";
pub const SUMS: &str = "SHA256SUMS";
pub const READY: &str = "READY";

/// A business failure whose `Display` is the Python helper's message text.
#[derive(Debug)]
pub struct ReleaseBundleError(String);

impl fmt::Display for ReleaseBundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ReleaseBundleError {}

impl From<std::io::Error> for ReleaseBundleError {
    fn from(err: std::io::Error) -> Self {
        ReleaseBundleError(err.to_string())
    }
}

/// Result alias for bundle operations.
pub type Result<T> = std::result::Result<T, ReleaseBundleError>;

fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(ReleaseBundleError(message.into()))
}

fn require(condition: bool, message: impl Into<String>) -> Result<()> {
    if condition {
        Ok(())
    } else {
        fail(message)
    }
}

/// The bundle argument and record model: `release_bundle/model.rs`.
mod model;

pub use model::{AuthorityArgs, BundleArgs, Record, StageArgs};

/// File records and source pins: `release_bundle/records.rs`.
mod records;

pub use records::record;
use records::{base_name, cli_pin, is_symlink, source_pins};

/// Tooling pins and their validation: `release_bundle/tooling.rs`.
mod tooling;

use tooling::{
    expected_tooling, is_lower_hex, require_cli_pin_pair, tooling_of, tooling_value, PinRole,
};

/// Release metadata validation: `release_bundle/metadata.rs`.
mod metadata;

use metadata::{metadata_value, sidecar_name};

struct Layout {
    artifacts: Vec<(&'static str, String)>,
    doc: String,
    files: BTreeSet<String>,
}

fn layout(version: &str, channel: &str) -> Layout {
    let artifacts: Vec<(&'static str, String)> = ROLES
        .iter()
        .map(|role| {
            let name = if *role == "setup" {
                format!("SummriseSetup-{version}-{channel}.exe")
            } else {
                format!("summrise-{role}-{version}-{channel}.exe")
            };
            (*role, name)
        })
        .collect();
    let doc = format!("release-{version}-{channel}.json");
    let mut files = BTreeSet::new();
    for (_, name) in &artifacts {
        files.insert(name.clone());
        files.insert(sidecar_name(name));
    }
    files.insert(doc.clone());
    files.insert(sidecar_name(&doc));
    Layout {
        artifacts,
        doc,
        files,
    }
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Signing and artifact verification primitives: `release_bundle/sign.rs`.
mod sign;

use sign::{run_signer, sign_sidecar, verify_artifact};

/// JSON value and file helpers: `release_bundle/json.rs`.
mod json;

pub use json::write_new;
use json::{get, read_json, sorted_pretty, sums_text};

/// The bundle verifier (`verify`): `release_bundle/verify.rs`.
mod verify;

pub use verify::verify;

fn resolve_lenient(path: &Path) -> PathBuf {
    if let Ok(resolved) = std::fs::canonicalize(path) {
        return resolved;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    // Canonicalize the longest existing ancestor, then re-apply the missing suffix.
    let mut existing = absolute.clone();
    let mut suffix: Vec<PathBuf> = Vec::new();
    while !existing.exists() {
        match existing.file_name() {
            Some(name) => {
                suffix.push(PathBuf::from(name));
                match existing.parent() {
                    Some(parent) => existing = parent.to_path_buf(),
                    None => break,
                }
            }
            None => break,
        }
    }
    let mut resolved = std::fs::canonicalize(&existing).unwrap_or(existing);
    for part in suffix.iter().rev() {
        if part.as_os_str() == ".." {
            resolved.pop();
        } else if part.as_os_str() != "." {
            resolved.push(part);
        }
    }
    resolved
}

fn is_inside(inner: &Path, outer: &Path) -> bool {
    // Python: `outer in candidate.parents` (strict ancestors only).
    inner.ancestors().skip(1).any(|a| a == outer)
}

/// The bundle stager (`stage`): `release_bundle/stage.rs`.
mod stage;

pub use stage::stage;

/// Python `invalidate_ready()`: on a failed verify, remove only this directory's own READY.
pub fn invalidate_ready(out: &Path) -> Result<()> {
    let ready = out.join(READY);
    if out.is_dir() && !is_symlink(out) && ready.is_file() && !is_symlink(&ready) {
        let expected = std::fs::canonicalize(out)?.join(READY);
        require(
            resolve_lenient(&ready) == expected,
            "READY resolved outside destination",
        )?;
        std::fs::remove_file(&ready)?;
    }
    Ok(())
}

fn json_python_str(value: &Value) -> String {
    // The `str(...)` spellings the authority comparison can distinguish.
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn field(value: &Value, key: &str) -> Value {
    get(value, key).cloned().unwrap_or(Value::Null)
}

/// The authority receipt validator: `release_bundle/authority.rs`.
mod authority;

pub use authority::authority;
