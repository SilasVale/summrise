//! The artifact roles, names and release-source list: `release_bundle/consts.rs`.
//!
//! Split from `release_bundle.rs`: the constants are unchanged and the parent
//! re-exports them.

/// The three artifact roles, in the Python layout order. P2 retired `shell`; C5e retired
/// `console`. R1 later adds `helper`, `desktop`, `hub`, `broker` and `relay` (8 roles / 22 assets).
pub const ROLES: [&str; 3] = ["launch", "device", "setup"];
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
