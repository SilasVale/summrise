//! The host-key pinning store: one trust table per device, read and written under one lock.
//!
//! A first connection records the server key's SHA-256 fingerprint for `host:port`; every later
//! connection must present the same one. A store that exists but cannot be parsed fails closed,
//! because a half-written file must not silently become an empty trust table.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::types::SshError;

/// The host-key pinning store at `<data>/known_hosts.json`.
///
/// One store per device: the lock is what serializes the trust table's read-modify-write. The
/// handle is cheap to clone; every clone shares the one file and the one lock.
#[derive(Clone)]
pub struct KnownHosts {
    inner: Arc<KnownHostsInner>,
}

struct KnownHostsInner {
    path: PathBuf,
    lock: Mutex<()>,
}

impl KnownHosts {
    /// The store a device writes at `<data>/known_hosts.json`.
    pub fn at(data: &Path) -> KnownHosts {
        KnownHosts {
            inner: Arc::new(KnownHostsInner {
                path: data.join("known_hosts.json"),
                lock: Mutex::new(()),
            }),
        }
    }

    /// The file the pins are kept in.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Check `fingerprint` against the pin for `host:port`, recording it on first use.
    ///
    /// `expected` is the caller's explicit fingerprint: when it is present the store is neither
    /// read nor written, because the caller already supplied the trust decision. A mismatch is
    /// [`SshError::HostKeyMismatch`] naming both fingerprints; it never rewrites the pin.
    pub(super) fn verify(
        &self,
        host: &str,
        port: u16,
        fingerprint: &str,
        expected: Option<&str>,
    ) -> Result<(), SshError> {
        if let Some(expected) = expected {
            return compare(host, port, expected, fingerprint);
        }

        let _guard = self
            .inner
            .lock
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut pins = self.load()?;
        let key = trust_key(host, port);
        match pins.get(&key) {
            Some(pinned) => compare(host, port, pinned, fingerprint),
            None => {
                pins.insert(key, fingerprint.to_owned());
                self.save(&pins)
            }
        }
    }

    /// Read the trust table; a missing file is a fresh table, a malformed one is a refusal.
    fn load(&self) -> Result<BTreeMap<String, String>, SshError> {
        match std::fs::read(self.path()) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| SshError::HostKeyStore {
                message: format!(
                    "{} is not a JSON host-key table; refusing to trust it",
                    self.path().display()
                ),
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(SshError::HostKeyStore {
                message: format!(
                    "cannot read {}: {error}; refusing to connect",
                    self.path().display()
                ),
            }),
        }
    }

    /// Replace the trust table atomically: temp sibling, flush, rename.
    fn save(&self, pins: &BTreeMap<String, String>) -> Result<(), SshError> {
        let path = self.path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| SshError::HostKeyStore {
                message: format!(
                    "cannot create {} for the host-key table: {error}",
                    parent.display()
                ),
            })?;
        }
        let bytes = serde_json::to_vec(pins).map_err(|error| SshError::HostKeyStore {
            message: format!("cannot encode the host-key table: {error}"),
        })?;
        let (temporary, mut file) =
            crate::fsutil::create_new_sibling(path).map_err(|error| SshError::HostKeyStore {
                message: format!("cannot create a temporary host-key table: {error}"),
            })?;
        if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&temporary);
            return Err(SshError::HostKeyStore {
                message: format!("cannot write the host-key table: {error}"),
            });
        }
        drop(file);
        if let Err(error) = std::fs::rename(&temporary, path) {
            let _ = std::fs::remove_file(&temporary);
            return Err(SshError::HostKeyStore {
                message: format!("cannot replace the host-key table: {error}"),
            });
        }
        Ok(())
    }
}

/// The store key for a host:port. A bare IPv6 address is bracketed so the port is unambiguous.
fn trust_key(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// The typed refusal for a fingerprint that is not the pinned one.
fn compare(host: &str, port: u16, expected: &str, actual: &str) -> Result<(), SshError> {
    if expected == actual {
        Ok(())
    } else {
        Err(SshError::HostKeyMismatch {
            host: host.to_owned(),
            port,
            expected: expected.to_owned(),
            actual: actual.to_owned(),
        })
    }
}
