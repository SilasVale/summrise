//! The artifact roles, names and release-source list: `release_bundle/consts.rs`.
//!
//! Split from `release_bundle.rs`: the constants are unchanged and the parent
//! re-exports them.

/// The eight artifact roles, in the Python layout order (R1 final 2.1.0 set). P2 retired
/// `shell` and C5e retired `console`; `helper`, `desktop`, `hub`, `broker` and `relay` joined
/// `launch`, `device` and `setup` for 8 roles / 22 assets.
pub const ROLES: [&str; 8] = [
    "launch", "device", "helper", "desktop", "hub", "broker", "relay", "setup",
];
/// Release sources whose bytes decide what the verifier accepts (Python `RELEASE_SOURCE_FILES`).
pub const RELEASE_SOURCE_FILES: [&str; 6] = [
    "src/verify.rs",
    "src/lib.rs",
    "src/document.rs",
    "src/bin/summrise-release/main.rs",
    "src/bin/summrise-release/commands.rs",
    "tests/cli.rs",
];

pub const INVENTORY: &str = "inventory.json";
pub const INVENTORY_SIG: &str = "inventory.sidecar.json";
pub const SUMS: &str = "SHA256SUMS";
pub const READY: &str = "READY";
