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

/// The artifact roles, names and release-source list: `release_bundle/consts.rs`.
mod consts;

pub use consts::{INVENTORY, INVENTORY_SIG, READY, RELEASE_SOURCE_FILES, ROLES, SUMS};

/// The bundle error and its helpers: `release_bundle/error.rs`.
mod error;

use error::{fail, require};
pub use error::{ReleaseBundleError, Result};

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

/// The bundle layout: `release_bundle/layout.rs`.
mod layout;

use layout::{layout, path_text, role_is_linux};

/// Signing and artifact verification primitives: `release_bundle/sign.rs`.
mod sign;

use sign::{run_signer, sign_sidecar, verify_artifact};

/// JSON value and file helpers: `release_bundle/json.rs`.
mod json;

pub use json::write_new;
use json::{field, get, json_python_str, read_json, sorted_pretty, sums_text};

/// The bundle verifier (`verify`): `release_bundle/verify.rs`.
mod verify;

pub use verify::verify;

/// Bundle path resolution and READY invalidation: `release_bundle/paths.rs`.
mod paths;

pub use paths::invalidate_ready;
use paths::{is_inside, resolve_lenient};

/// The bundle stager (`stage`): `release_bundle/stage.rs`.
mod stage;

pub use stage::stage;

/// The authority receipt validator: `release_bundle/authority.rs`.
mod authority;

pub use authority::authority;
