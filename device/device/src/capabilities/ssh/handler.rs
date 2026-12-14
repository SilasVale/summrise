//! The client's key-exchange half: the handler russh calls for every host key a server presents,
//! and the record of what it observed.

use std::sync::{Arc, Mutex};

use russh::client;
use russh::keys::{HashAlg, PublicKeyOrCertificate};

use super::known_hosts::KnownHosts;
use super::types::SshError;

/// What the key exchange observed, so the session can report the fingerprint that was checked.
#[derive(Clone, Default)]
pub(super) struct ObservedKey(Arc<Mutex<Option<String>>>);

impl ObservedKey {
    fn set(&self, fingerprint: &str) {
        *self.0.lock().unwrap_or_else(|poison| poison.into_inner()) = Some(fingerprint.to_owned());
    }

    pub(super) fn take(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
    }
}

/// The client half of the host-key check: every key the server presents is verified before the
/// connection can continue.
pub struct ClientHandler {
    pub(super) host: String,
    pub(super) port: u16,
    /// The caller's explicit fingerprint; `None` means the store decides.
    pub(super) expected: Option<String>,
    pub(super) known_hosts: KnownHosts,
    pub(super) observed: ObservedKey,
}

impl client::Handler for ClientHandler {
    type Error = SshError;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // A certificate is not a pinned key: the store records a bare key fingerprint, and
        // reading a certificate as its inner key would pin something weaker than the identity the
        // CA vouched for. Certificate host keys are not a supported feature, so the connection is
        // refused rather than trusted on an interpretation the pin does not imply.
        if key.certificate().is_some() {
            return Err(SshError::Connect {
                host: self.host.clone(),
                reason: "the server presented a certificate host key, which this client does not \
                         accept"
                    .to_owned(),
            });
        }
        let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        self.observed.set(&fingerprint);
        self.known_hosts.verify(
            &self.host,
            self.port,
            &fingerprint,
            self.expected.as_deref(),
        )?;
        Ok(true)
    }
}
