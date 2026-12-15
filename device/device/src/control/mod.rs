//! The device control role (C5b M3a): the one device that hosts the workspace
//! stores and mints every duty fact under the epoch subkey, so the console binary
//! can retire without minting leaving the fleet.
//!
//! Assembly is store-first, then subkey: the hosted store is opened under its
//! single-writer lock (a second control instance on the same directory refuses at
//! startup — one control device holds one epoch), then the configured subkey is
//! loaded and chain-checked against the pinned root anchor at the hosted
//! workspace's epoch. The role holds no root seed at any point: the anchor is the
//! root's public half, the same pin every device verifier already trusts.
//!
//! Serving is deliberately not wired in M3a: the entry relay target switches to
//! this role's door, and the console handlers are deleted, in M3b. What lands here
//! is the role itself — configuration, hosted stores, and the six mint duties
//! (assertion and grant in [`mint`], enrollment in [`enroll`], route grants in
//! [`route`], revocations and the control-state fact in [`revocations`]) — each
//! chain-checked through the protocol crate's one helper, each wire shape
//! unchanged.
#![allow(dead_code)]

use std::path::Path;

use ed25519_dalek::VerifyingKey;
use summrise_protocol::subkey::Subkey;

pub(crate) mod config;
pub(crate) mod enroll;
pub(crate) mod mint;
pub(crate) mod revocations;
pub(crate) mod route;
pub(crate) mod store;

pub(crate) use config::ControlConfig;
pub(crate) use store::ControlStore;

/// Lowercase-hex encode bytes: the signature spelling every mint here emits.
pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Why the control role refused to assemble.
#[derive(Debug)]
pub(crate) enum OpenError {
    /// The hosted store refused (locked, malformed, or unwritable).
    Store(store::StoreError),
    /// The subkey configuration refused (unreadable, malformed, or unchained).
    Config(config::ControlConfigError),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Store(error) => write!(f, "control store: {error}"),
            OpenError::Config(error) => write!(f, "control subkey: {error}"),
        }
    }
}

impl std::error::Error for OpenError {}

/// The assembled control role: hosted stores, the minting subkey, and the root
/// anchor both were checked against.
pub(crate) struct ControlRole {
    store: ControlStore,
    subkey: Subkey,
    root_anchor: VerifyingKey,
}

impl ControlRole {
    /// Assemble the role over `data`: acquire the single-writer store lock, then
    /// load and chain-check the configured subkey at the hosted workspace epoch.
    /// Any refusal leaves no lock held and no fallback taken.
    pub(crate) fn open(
        data: &Path,
        config: &ControlConfig,
        root_anchor: &VerifyingKey,
        now_ms: u64,
    ) -> Result<ControlRole, OpenError> {
        let store = ControlStore::open(data).map_err(OpenError::Store)?;
        let subkey = config
            .load_subkey(root_anchor, store.workspace().grant_epoch, now_ms)
            .map_err(OpenError::Config)?;
        Ok(ControlRole {
            store,
            subkey,
            root_anchor: *root_anchor,
        })
    }

    /// The hosted stores.
    pub(crate) fn store(&self) -> &ControlStore {
        &self.store
    }

    /// The hosted stores, mutably (every mutation persists its own file).
    pub(crate) fn store_mut(&mut self) -> &mut ControlStore {
        &mut self.store
    }

    /// The epoch subkey every mint signs with.
    pub(crate) fn subkey(&self) -> &Subkey {
        &self.subkey
    }

    /// The root anchor the subkey chain-checks against.
    pub(crate) fn root_anchor(&self) -> &VerifyingKey {
        &self.root_anchor
    }

    /// The mint view of the configured subkey: the one borrow the duty chain checks hand
    /// to `summrise_protocol::subkey::subkey_signing_key`.
    pub(crate) fn mint_view(&self) -> summrise_protocol::subkey::SubkeyMint<'_> {
        self.subkey.mint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use summrise_protocol::sign_subkey;

    const ROOT_SEED: [u8; 32] = [0x43; 32];
    const SUBKEY_SEED: [u8; 32] = [0x44; 32];
    const NOW: u64 = 1_700_000_000_000;

    #[test]
    fn assembly_locks_the_store_and_loads_the_chained_subkey() {
        let dir = crate::test_support::TempDir::new("control-open");
        let root = SigningKey::from_bytes(&ROOT_SEED);
        let subkey = SigningKey::from_bytes(&SUBKEY_SEED);
        let seed_path = dir.join("subkey.seed");
        std::fs::write(&seed_path, hex_encode(&SUBKEY_SEED)).expect("seed");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&seed_path, std::fs::Permissions::from_mode(0o600))
                .expect("private");
        }
        let cert = sign_subkey(&root, 1, &subkey.verifying_key(), NOW - 1_000);
        let cert_path = dir.join("subkey.json");
        std::fs::write(
            &cert_path,
            serde_json::to_string(&cert.to_value()).expect("serializes"),
        )
        .expect("cert");
        let config = ControlConfig {
            subkey: config::SubkeyConfig {
                key_file: seed_path,
                certificate_file: cert_path,
                min_epoch: 1,
            },
        };
        let role = ControlRole::open(dir.as_ref(), &config, &root.verifying_key(), NOW)
            .expect("assembles at the fresh workspace epoch");
        assert_eq!(role.subkey().key.verifying_key(), subkey.verifying_key());
        assert_eq!(role.mint_view().key.verifying_key(), subkey.verifying_key());
        assert_eq!(role.mint_view().min_epoch, 1);
        // The single-writer lock is held: a second assembly on this directory refuses.
        assert!(matches!(
            ControlRole::open(dir.as_ref(), &config, &root.verifying_key(), NOW),
            Err(OpenError::Store(store::StoreError::Locked))
        ));
    }
}
