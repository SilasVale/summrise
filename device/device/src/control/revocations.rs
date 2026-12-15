//! Peer-revocation issuance and the control-state fact on the control role, ported
//! from the console's `revocations.rs` and `http/c4.rs`.
//!
//! A revocation appends one peer and bumps the snapshot epoch; the snapshot is
//! signed by the epoch subkey after its certificate chain-checks to the pinned root
//! at the workspace epoch being minted at (`signed_epoch`, the mint-side binding the
//! snapshot itself does not carry), and the certificate rides beside the snapshot as
//! an additive `subkey` sibling — the persisted shape the device revocation pin
//! already reads. The file is written before the in-memory snapshot moves: a
//! revocation that cannot persist must not be delivered as remembered.
//!
//! The control-state fact is the signed current-epoch statement connected devices
//! confirm against; signing it is the same chain-check-then-sign, and the frame
//! construction here is the c4 port. Broadcasting a frame to connected devices is
//! transport, which lands with the serving wiring (M3b), not with the mint.

use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, Signer as _, VerifyingKey};
use summrise_protocol::subkey::Subkey;
use summrise_protocol::{
    ControlStateV1, Frame as ProtocolFrame, PeerRevocationsV1, SubkeyCertificate,
};

/// The persisted snapshot's file, the same name the device revocation pin reads.
pub(crate) const REVOCATIONS_FILE: &str = "peer-revocations.json";

/// Why a revocation issuance was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RevocationError {
    /// The stored file does not verify as this workspace's snapshot.
    Broken,
    /// The configured epoch subkey does not chain to the pinned root at the signed
    /// epoch, or is not the key its certificate names.
    SubkeyInvalid,
    /// The snapshot could not be serialized or persisted.
    Io,
}

impl std::fmt::Display for RevocationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RevocationError::Broken => {
                f.write_str("the stored peer revocation snapshot does not verify")
            }
            RevocationError::SubkeyInvalid => {
                f.write_str("the revocation subkey chain did not verify")
            }
            RevocationError::Io => f.write_str("the revocation snapshot could not be persisted"),
        }
    }
}

impl std::error::Error for RevocationError {}

/// The hosted revocation snapshot: the last signed state and its signing certificate.
pub(crate) struct ControlRevocations {
    path: PathBuf,
    snapshot: Option<PeerRevocationsV1>,
    certificate: Option<SubkeyCertificate>,
}

impl ControlRevocations {
    /// Load the persisted snapshot under `data`, verifying it whole: the certificate
    /// (when one rides beside it) chain-checks to the pinned root at its own epoch
    /// under `min_epoch`, the signature verifies under the chained key, and the
    /// workspace matches. Absent is the empty snapshot; present-but-malformed is
    /// [`RevocationError::Broken`], never an ignored file a later append guesses over.
    pub(crate) fn load(
        data: &Path,
        root: &VerifyingKey,
        workspace: &str,
        min_epoch: u64,
        now_ms: u64,
    ) -> Result<ControlRevocations, RevocationError> {
        let path = data.join(REVOCATIONS_FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ControlRevocations {
                    path,
                    snapshot: None,
                    certificate: None,
                })
            }
            Err(_) => return Err(RevocationError::Broken),
        };
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| RevocationError::Broken)?;
        let snapshot =
            PeerRevocationsV1::from_value(&value).map_err(|_| RevocationError::Broken)?;
        let certificate = match value.get("subkey") {
            None | Some(serde_json::Value::Null) => None,
            Some(sibling) => {
                Some(SubkeyCertificate::from_value(sibling).map_err(|_| RevocationError::Broken)?)
            }
        };
        verify(
            &snapshot,
            root,
            certificate.as_ref(),
            min_epoch,
            workspace,
            now_ms,
        )
        .map_err(|_| RevocationError::Broken)?;
        Ok(ControlRevocations {
            path,
            snapshot: Some(snapshot),
            certificate,
        })
    }

    /// The current snapshot, when one has been issued.
    pub(crate) fn snapshot(&self) -> Option<&PeerRevocationsV1> {
        self.snapshot.as_ref()
    }

    /// Append `peer` and bump the epoch, or `Ok(None)` when already revoked.
    ///
    /// `signed_epoch` is the workspace grant epoch just bumped by the caller — the
    /// mint-side epoch binding. The snapshot is signed by the subkey only after its
    /// certificate chain-checks to the pinned root at that epoch and names the
    /// configured key; any failure is [`RevocationError::SubkeyInvalid`] and nothing
    /// is written.
    pub(crate) fn revoke(
        &mut self,
        peer: &str,
        now_ms: u64,
        root: &VerifyingKey,
        subkey: &Subkey,
        workspace: &str,
        signed_epoch: u64,
    ) -> Result<Option<u64>, RevocationError> {
        let mut peers = self
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.peers.clone())
            .unwrap_or_default();
        if peers.iter().any(|entry| entry == peer) {
            return Ok(None);
        }
        peers.push(peer.to_owned());
        peers.sort();
        let epoch = self
            .snapshot
            .as_ref()
            .map_or(1, |snapshot| snapshot.revocation_epoch.saturating_add(1));
        let mut signed = PeerRevocationsV1::new(workspace, epoch, now_ms, peers, &"00".repeat(64))
            .map_err(|_| RevocationError::Broken)?;
        let (signing, certificate) = summrise_protocol::subkey::subkey_signing_key(
            root,
            subkey.mint(),
            signed_epoch,
            now_ms,
        )
        .map_err(|_| RevocationError::SubkeyInvalid)?;
        signed.signature = super::hex_encode(
            &signing
                .sign(signed.canonical_message().as_bytes())
                .to_bytes(),
        );
        super::store::write_json_atomic(
            &self.path,
            "the hosted revocation snapshot",
            &stored_value(&signed, Some(&certificate)),
        )
        .map_err(|_| RevocationError::Io)?;
        self.snapshot = Some(signed);
        self.certificate = Some(certificate);
        Ok(Some(epoch))
    }
}

/// The persisted shape: the bare snapshot with the signing certificate as an additive
/// sibling. An older reader ignores the unknown member.
fn stored_value(
    snapshot: &PeerRevocationsV1,
    certificate: Option<&SubkeyCertificate>,
) -> serde_json::Value {
    let mut value = serde_json::to_value(snapshot).expect("the snapshot serializes");
    if let Some(certificate) = certificate {
        value["subkey"] = certificate.to_value();
    }
    value
}

/// Select the key a snapshot's signature is checked with, then verify it, then the
/// workspace. A certificate is believed only after its chain verifies (root
/// signature, floor, expiry — the match is trivial against its own epoch, the
/// snapshot naming no grant epoch); no certificate is the root path, unchanged.
fn verify(
    snapshot: &PeerRevocationsV1,
    root: &VerifyingKey,
    certificate: Option<&SubkeyCertificate>,
    min_epoch: u64,
    workspace: &str,
    now_ms: u64,
) -> Result<(), &'static str> {
    let key = match certificate {
        None => *root,
        Some(certificate) => certificate
            .verify_chain(root, min_epoch, certificate.epoch, now_ms)
            .map_err(|_| "the subkey certificate does not chain to the pinned root")?,
    };
    let raw =
        decode_signature(&snapshot.signature).ok_or("the signature is not 64 bytes of hex")?;
    key.verify_strict(
        snapshot.canonical_message().as_bytes(),
        &Signature::from_bytes(&raw),
    )
    .map_err(|_| "the signature is not the chained key's")?;
    if snapshot.workspace != workspace {
        return Err("the snapshot names another workspace");
    }
    Ok(())
}

/// Decode a 128-hex signature.
fn decode_signature(hex: &str) -> Option<[u8; 64]> {
    if hex.len() != 128 {
        return None;
    }
    let mut out = [0u8; 64];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Sign one control-state fact with the epoch subkey, returning its hex signature and
/// the certificate to carry beside it. Any chain failure is `None`: a fact that
/// cannot be lawfully signed is not sent.
pub(crate) fn sign_control_fact(
    control: &ControlStateV1,
    root: &VerifyingKey,
    subkey: &Subkey,
    now_ms: u64,
) -> Option<(String, SubkeyCertificate)> {
    let (signing, certificate) = summrise_protocol::subkey::subkey_signing_key(
        root,
        subkey.mint(),
        control.grant_epoch,
        now_ms,
    )
    .ok()?;
    Some((
        super::hex_encode(
            &signing
                .sign(control.canonical_message().as_bytes())
                .to_bytes(),
        ),
        certificate,
    ))
}

/// The signed current-epoch fact as a control-only frame (JSON), the certificate
/// riding in the frame's `subkey` member. The c4 construction, on this role's key.
pub(crate) fn signed_control_frame(
    root: &VerifyingKey,
    subkey: &Subkey,
    workspace: &str,
    epoch: u64,
    now_ms: u64,
) -> Option<String> {
    let mut control = ControlStateV1::new(workspace, epoch, now_ms, &"00".repeat(64)).ok()?;
    let (signature, certificate) = sign_control_fact(&control, root, subkey, now_ms)?;
    control.signature = signature;
    serde_json::to_string(&ProtocolFrame {
        id: 0,
        mcp: None,
        subscribe: None,
        events: None,
        unsubscribe: None,
        grant: None,
        token: None,
        principal: None,
        trace: None,
        control: Some(control),
        entry: None,
        revocations: None,
        entry_stream: None,
        entry_stream_up: None,
        subkey: Some(certificate),
    })
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use summrise_protocol::sign_subkey;

    const ROOT_SEED: [u8; 32] = [0x43; 32];
    const SUBKEY_SEED: [u8; 32] = [0x44; 32];
    const NOW: u64 = 1_700_000_000_000;
    const EPOCH: u64 = 3;

    fn root() -> SigningKey {
        SigningKey::from_bytes(&ROOT_SEED)
    }

    fn configured() -> Subkey {
        let key = SigningKey::from_bytes(&SUBKEY_SEED);
        Subkey {
            certificate: sign_subkey(&root(), EPOCH, &key.verifying_key(), NOW - 1_000),
            key,
            min_epoch: EPOCH,
        }
    }

    fn workspace() -> String {
        "a".repeat(32)
    }

    #[test]
    fn a_revocation_persists_with_its_certificate_and_reloads_verified() {
        let dir = crate::test_support::TempDir::new("control-revocations");
        let peer = "d".repeat(64);
        let mut revocations = ControlRevocations::load(
            dir.as_ref(),
            &root().verifying_key(),
            &workspace(),
            EPOCH,
            NOW,
        )
        .expect("an absent snapshot loads empty");
        assert!(revocations.snapshot().is_none());
        assert_eq!(
            revocations
                .revoke(
                    &peer,
                    NOW,
                    &root().verifying_key(),
                    &configured(),
                    &workspace(),
                    EPOCH
                )
                .expect("revokes"),
            Some(1)
        );
        assert_eq!(
            revocations
                .revoke(
                    &peer,
                    NOW,
                    &root().verifying_key(),
                    &configured(),
                    &workspace(),
                    EPOCH
                )
                .expect("again"),
            None,
            "an already-revoked peer changes nothing"
        );
        let other = "e".repeat(64);
        assert_eq!(
            revocations
                .revoke(
                    &other,
                    NOW,
                    &root().verifying_key(),
                    &configured(),
                    &workspace(),
                    EPOCH
                )
                .expect("second peer"),
            Some(2)
        );
        let reloaded = ControlRevocations::load(
            dir.as_ref(),
            &root().verifying_key(),
            &workspace(),
            EPOCH,
            NOW,
        )
        .expect("the persisted snapshot verifies");
        let snapshot = reloaded.snapshot().expect("present");
        assert_eq!(snapshot.revocation_epoch, 2);
        assert_eq!(snapshot.peers, vec![peer, other]);
        let text = std::fs::read_to_string(dir.join(REVOCATIONS_FILE)).expect("the file");
        assert!(
            text.contains("\"subkey\""),
            "the certificate rides beside the snapshot"
        );
    }

    #[test]
    fn a_broken_chain_writes_nothing_and_a_tampered_file_refuses_to_load() {
        let dir = crate::test_support::TempDir::new("control-revocations-broken");
        let mut mismatched = configured();
        mismatched.certificate = sign_subkey(
            &root(),
            EPOCH + 1,
            &SigningKey::from_bytes(&SUBKEY_SEED).verifying_key(),
            NOW - 1_000,
        );
        let mut revocations = ControlRevocations::load(
            dir.as_ref(),
            &root().verifying_key(),
            &workspace(),
            EPOCH,
            NOW,
        )
        .expect("loads empty");
        assert_eq!(
            revocations
                .revoke(
                    &"d".repeat(64),
                    NOW,
                    &root().verifying_key(),
                    &mismatched,
                    &workspace(),
                    EPOCH
                )
                .err(),
            Some(RevocationError::SubkeyInvalid)
        );
        assert!(
            !dir.join(REVOCATIONS_FILE).exists(),
            "a refused revocation is not persisted as if delivered"
        );
        // A snapshot signed by the true subkey, then tampered with, refuses to load.
        revocations
            .revoke(
                &"d".repeat(64),
                NOW,
                &root().verifying_key(),
                &configured(),
                &workspace(),
                EPOCH,
            )
            .expect("revokes");
        let mut value: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join(REVOCATIONS_FILE)).expect("file"),
        )
        .expect("json");
        value["signature"] = serde_json::Value::String("00".repeat(64));
        std::fs::write(
            dir.join(REVOCATIONS_FILE),
            serde_json::to_string(&value).expect("serializes"),
        )
        .expect("tampered");
        assert_eq!(
            ControlRevocations::load(
                dir.as_ref(),
                &root().verifying_key(),
                &workspace(),
                EPOCH,
                NOW
            )
            .err()
            .map(|error| format!("{error}")),
            Some(RevocationError::Broken.to_string())
        );
    }

    #[test]
    fn a_control_frame_signs_and_chains() {
        let frame = signed_control_frame(
            &root().verifying_key(),
            &configured(),
            &workspace(),
            EPOCH,
            NOW,
        )
        .expect("signs");
        let parsed: ProtocolFrame = serde_json::from_str(&frame).expect("parses");
        let control = parsed.control.expect("a control fact");
        let certificate = parsed.subkey.expect("a certificate beside it");
        let chained = certificate
            .verify_chain(&root().verifying_key(), EPOCH, EPOCH, NOW)
            .expect("chains");
        let raw = decode_signature(&control.signature).expect("hex");
        assert!(chained
            .verify_strict(
                control.canonical_message().as_bytes(),
                &Signature::from_bytes(&raw)
            )
            .is_ok());
        // A subkey whose certificate another root signed signs nothing.
        let mut foreign = configured();
        foreign.certificate = sign_subkey(
            &SigningKey::from_bytes(&[0x53; 32]),
            EPOCH,
            &foreign.key.verifying_key(),
            NOW - 1_000,
        );
        assert!(
            signed_control_frame(&root().verifying_key(), &foreign, &workspace(), EPOCH, NOW)
                .is_none()
        );
    }
}
