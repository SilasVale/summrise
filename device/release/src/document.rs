//! The signed release document (design §4.4, §6).
//!
//! One document names one artifact, one version, one channel and one floor. It carries two
//! signatures by the same release key:
//!
//! * `signature` covers the **whole policy** — exactly
//!   `"{version}\n{channel}\n{sha256}\n{artifactUrl}\n{minVersion}\n{issuedAtMs}"`, one line each,
//!   no trailing newline. Every fact the device acts on is therefore signed: a CDN that can rewrite
//!   `minVersion` or point `artifactUrl` elsewhere without the key produces a document `verify`
//!   refuses.
//! * `artifact_signature` covers the older `"{version}\n{channel}\n{sha256}"` message. That is the
//!   exact bytes `summrise-device`'s stager and `summrise-launch` already verify, so the stager's
//!   contract does not change: the updater hands it this signature after the policy check.
//!
//! `issuedAtMs` is enforced, not recorded: [`verify`] refuses a document older than
//! [`MAX_ISSUED_AGE_MS`] (180 days) or issued more than [`MAX_ISSUED_FUTURE_MS`] (10 minutes) in the
//! future. [`verify_at`] takes the clock as an argument so a test can pin it.
//!
//! The document is parsed with `deny_unknown_fields`: a key this build has not heard of is a
//! document this build does not understand, and silently ignoring it is how a release acquires a
//! meaning nobody signed.

use std::fmt;
use std::str::FromStr;

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use summrise_core::manifest::Version;

mod error;

pub use error::*;

mod channel;

pub use channel::*;

mod selection;

pub use selection::*;

mod verify;

pub use verify::*;

/// The longest a signed document stays usable: 180 days.
///
/// A release document is a policy, and an old policy is how a rollback is replayed. The window is
/// generous enough for a release that sits on a CDN while a fleet updates and short enough that a
/// document signed a year ago is not treated as current.
pub const MAX_ISSUED_AGE_MS: u64 = 180 * 24 * 60 * 60 * 1_000;

/// How far ahead of the local clock a document may be issued: 10 minutes.
///
/// The allowance absorbs ordinary clock skew between the signing host and the device without letting
/// a document scheduled for the future become valid early.
pub const MAX_ISSUED_FUTURE_MS: u64 = 10 * 60 * 1_000;

/// The release document a device fetches, verifies and then stages.
///
/// The field order is the JSON order. `signature` covers every policy field through
/// [`canonical_message`]; `artifact_signature` covers the stager's three-part
/// [`artifact_message`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseDocument {
    /// The release's version, as `major.minor.patch`.
    pub version: String,
    /// The channel the signature was made for.
    pub channel: Channel,
    /// Lower-hex SHA-256 of the artifact.
    pub sha256: String,
    /// Where the artifact is fetched from.
    pub artifact_url: String,
    /// The oldest version this release will let a device stay on.
    pub min_version: String,
    /// Millisecond Unix time the document was signed.
    pub issued_at_ms: u64,
    /// Lower-hex ed25519 signature over [`artifact_message`], the stager's three-part message.
    pub artifact_signature: String,
    /// Lower-hex ed25519 signature over [`canonical_message`], the whole policy.
    pub signature: String,
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};

    use super::*;

    const SHA: &str = "b1946ac92492d2347c6235b4d2611184a5a35f7e9a2f3c2d1e0f9a8b7c6d5e4f";
    const TEST_SEED: [u8; 32] = [7u8; 32];

    fn signing_key() -> SigningKey {
        SigningKey::from_bytes(&TEST_SEED)
    }

    fn hex_encode(bytes: &[u8]) -> String {
        use std::fmt::Write as _;

        let mut text = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            let _ = write!(text, "{byte:02x}");
        }
        text
    }

    fn document(version: &str, channel: Channel, min_version: &str) -> ReleaseDocument {
        ReleaseDocument {
            version: version.to_owned(),
            channel,
            sha256: SHA.to_owned(),
            artifact_url: "https://example.test/summrise-device.exe".to_owned(),
            min_version: min_version.to_owned(),
            issued_at_ms: 1_700_000_000_000,
            artifact_signature: "00".repeat(64),
            signature: "00".repeat(64),
        }
    }

    fn signed_document(version: &str, channel: Channel, min_version: &str) -> ReleaseDocument {
        signed_document_at(version, channel, min_version, 1_700_000_000_000)
    }

    fn signed_document_at(
        version: &str,
        channel: Channel,
        min_version: &str,
        issued_at_ms: u64,
    ) -> ReleaseDocument {
        let key = signing_key();
        let mut document = document(version, channel, min_version);
        document.issued_at_ms = issued_at_ms;
        let artifact_signature = key.sign(artifact_message(&document).as_bytes());
        let signature = key.sign(canonical_message(&document).as_bytes());
        document.artifact_signature = hex_encode(&artifact_signature.to_bytes());
        document.signature = hex_encode(&signature.to_bytes());
        document
    }

    #[test]
    fn the_artifact_message_is_still_exactly_three_lines() {
        let stable = document("2.0.3", Channel::Stable, "2.0.0");
        let canary = document("2.0.3", Channel::Canary, "2.0.0");

        let message = artifact_message(&stable);

        assert_eq!(message, format!("2.0.3\nstable\n{SHA}"));
        assert_eq!(artifact_message(&canary), format!("2.0.3\ncanary\n{SHA}"));
        assert_eq!(message.lines().count(), 3);
        assert!(!message.ends_with('\n'), "there is no trailing separator");
    }

    #[test]
    fn the_canonical_message_covers_the_whole_policy() {
        let document = document("2.0.3", Channel::Stable, "2.0.0");

        let message = canonical_message(&document);

        assert_eq!(
            message,
            format!(
                "2.0.3\nstable\n{SHA}\nhttps://example.test/summrise-device.exe\n2.0.0\n1700000000000"
            ),
            "minVersion, artifactUrl and issuedAtMs are policy facts and must be signed"
        );
        assert_eq!(message.lines().count(), 6);
        assert!(!message.ends_with('\n'), "there is no trailing separator");
    }

    #[test]
    fn channel_names_are_the_closed_lowercase_pair() {
        assert_eq!(Channel::Stable.as_str(), "stable");
        assert_eq!(Channel::Canary.as_str(), "canary");
        assert_eq!("stable".parse::<Channel>(), Ok(Channel::Stable));
        assert_eq!("canary".parse::<Channel>(), Ok(Channel::Canary));
        assert_eq!(
            "beta".parse::<Channel>(),
            Err(ReleaseError::UnknownChannel("beta".to_owned()))
        );
    }

    #[test]
    fn a_document_round_trips_with_camel_case_fields_and_lowercase_channels() {
        let document = signed_document("2.0.3", Channel::Stable, "2.0.0");

        let value = serde_json::to_value(&document).expect("the document serializes");

        assert_eq!(value["channel"], serde_json::json!("stable"));
        assert_eq!(
            value["artifactUrl"],
            serde_json::json!("https://example.test/summrise-device.exe")
        );
        assert_eq!(value["minVersion"], serde_json::json!("2.0.0"));
        assert_eq!(value["issuedAtMs"], serde_json::json!(1_700_000_000_000u64));
        assert_eq!(
            value["artifactSignature"],
            serde_json::json!(document.artifact_signature)
        );
        assert_eq!(value["signature"], serde_json::json!(document.signature));
        assert!(
            value.get("artifact_url").is_none(),
            "the wire spelling is artifactUrl: {value}"
        );
        assert!(
            value.get("min_version").is_none(),
            "the wire spelling is minVersion: {value}"
        );
        assert_eq!(
            serde_json::from_value::<ReleaseDocument>(value).expect("the document parses"),
            document
        );
    }

    #[test]
    fn an_unknown_field_is_rejected() {
        let document = signed_document("2.0.3", Channel::Stable, "2.0.0");
        let mut value = serde_json::to_value(&document).expect("the document serializes");
        value["notes"] = serde_json::json!("an unsigned fact this build does not know");

        let parsed = serde_json::from_value::<ReleaseDocument>(value);

        assert!(
            parsed.is_err(),
            "an unknown field must not parse: {parsed:?}"
        );
    }

    #[test]
    fn a_signed_document_verifies() {
        let key = signing_key();
        let document = signed_document("2.0.3", Channel::Stable, "2.0.0");

        assert_eq!(
            verify_at(&document, &key.verifying_key(), document.issued_at_ms),
            Ok(())
        );

        let other = SigningKey::from_bytes(&[8u8; 32]);
        assert_eq!(
            verify_at(&document, &other.verifying_key(), document.issued_at_ms),
            Err(ReleaseError::Signature),
            "a signature is not transferable between keys"
        );
    }

    #[test]
    fn a_tampered_sha256_fails_verification() {
        let key = signing_key();
        let mut document = signed_document("2.0.3", Channel::Stable, "2.0.0");
        document.sha256 = "0".repeat(64);

        assert_eq!(
            verify_at(&document, &key.verifying_key(), document.issued_at_ms),
            Err(ReleaseError::Signature)
        );
    }

    #[test]
    fn a_tampered_version_or_channel_fails_verification() {
        let key = signing_key();

        let mut version = signed_document("2.0.3", Channel::Stable, "2.0.0");
        version.version = "2.0.4".to_owned();
        assert_eq!(
            verify_at(&version, &key.verifying_key(), version.issued_at_ms),
            Err(ReleaseError::Signature)
        );

        let mut channel = signed_document("2.0.3", Channel::Stable, "2.0.0");
        channel.channel = Channel::Canary;
        assert_eq!(
            verify_at(&channel, &key.verifying_key(), channel.issued_at_ms),
            Err(ReleaseError::Signature)
        );
    }

    #[test]
    fn a_tampered_floor_or_artifact_url_fails_verification() {
        let key = signing_key();
        let now = 1_700_000_000_000;

        // The reviewer's attack: the document was signed with a floor of 9.0.0, then edited down so
        // a 0.0.1 device would be eligible. The policy signature must cover the floor.
        let mut floor = signed_document_at("2.0.3", Channel::Stable, "9.0.0", now);
        floor.min_version = "0.0.1".to_owned();
        assert_eq!(
            verify_at(&floor, &key.verifying_key(), now),
            Err(ReleaseError::Signature)
        );

        // Redirecting the artifact is the same tamper, one field over.
        let mut url = signed_document("2.0.3", Channel::Stable, "2.0.0");
        url.artifact_url = "https://attacker.test/summrise-device.exe".to_owned();
        assert_eq!(
            verify_at(&url, &key.verifying_key(), now),
            Err(ReleaseError::Signature)
        );

        // The issue time is a policy fact too: editing it must not be able to revive a stale replay.
        let mut issued = signed_document("2.0.3", Channel::Stable, "2.0.0");
        issued.issued_at_ms += 1;
        assert_eq!(
            verify_at(&issued, &key.verifying_key(), now),
            Err(ReleaseError::Signature)
        );
    }

    #[test]
    fn a_document_is_fresh_for_180_days_and_10_minutes_ahead() {
        let key = signing_key();
        let issued = 1_700_000_000_000;
        let document = signed_document_at("2.0.3", Channel::Stable, "2.0.0", issued);

        assert_eq!(
            verify_at(&document, &key.verifying_key(), issued + MAX_ISSUED_AGE_MS),
            Ok(()),
            "exactly 180 days old is still inside the window"
        );
        assert_eq!(
            verify_at(
                &document,
                &key.verifying_key(),
                issued + MAX_ISSUED_AGE_MS + 1
            ),
            Err(ReleaseError::Expired {
                issued_at_ms: issued,
                now_ms: issued + MAX_ISSUED_AGE_MS + 1,
            })
        );
        assert_eq!(
            verify_at(
                &document,
                &key.verifying_key(),
                issued - MAX_ISSUED_FUTURE_MS
            ),
            Ok(()),
            "exactly 10 minutes ahead is inside the skew allowance"
        );
        assert_eq!(
            verify_at(
                &document,
                &key.verifying_key(),
                issued - MAX_ISSUED_FUTURE_MS - 1
            ),
            Err(ReleaseError::IssuedInFuture {
                issued_at_ms: issued,
                now_ms: issued - MAX_ISSUED_FUTURE_MS - 1,
            })
        );
    }

    #[test]
    fn a_malformed_signature_is_named_before_it_is_checked() {
        let key = signing_key();
        let mut document = signed_document("2.0.3", Channel::Stable, "2.0.0");
        document.signature = "not hex".to_owned();

        assert_eq!(
            verify_at(&document, &key.verifying_key(), document.issued_at_ms),
            Err(ReleaseError::MalformedSignature("not hex".to_owned()))
        );
    }

    #[test]
    fn stable_refuses_a_canary_document() {
        let document = document("2.0.3", Channel::Canary, "2.0.0");

        assert_eq!(
            select(&document, Channel::Stable, "2.0.0"),
            Err(ReleaseError::Channel)
        );
    }

    #[test]
    fn canary_accepts_both_channels() {
        for channel in [Channel::Stable, Channel::Canary] {
            let document = document("2.0.3", channel, "2.0.0");

            assert_eq!(
                select(&document, Channel::Canary, "2.0.0"),
                Ok(Selection::Update),
                "a canary device accepts a {channel} document"
            );
        }
    }

    #[test]
    fn the_same_version_is_up_to_date_not_a_downgrade() {
        let document = document("2.0.3", Channel::Stable, "2.0.0");

        assert_eq!(
            select(&document, Channel::Stable, "2.0.3"),
            Ok(Selection::UpToDate),
            "re-running the check that is already installed succeeds without staging anything"
        );
        assert_eq!(
            select(&document, Channel::Canary, "2.0.3"),
            Ok(Selection::UpToDate),
            "the equality rule is the same on both channels"
        );
    }

    #[test]
    fn a_release_below_its_minimum_is_refused() {
        let document = document("2.0.0", Channel::Stable, "2.0.3");

        assert_eq!(
            select(&document, Channel::Stable, "1.0.0"),
            Err(ReleaseError::BelowMinimum)
        );
    }

    #[test]
    fn an_older_release_is_refused_as_older_than_installed() {
        let document = document("2.0.3", Channel::Stable, "2.0.0");

        for installed in ["2.0.4", "2.1.0"] {
            assert_eq!(
                select(&document, Channel::Stable, installed),
                Err(ReleaseError::OlderThanInstalled),
                "{installed} must not take the older 2.0.3"
            );
        }
    }

    #[test]
    fn a_newer_release_above_the_floor_is_accepted() {
        let document = document("2.0.3", Channel::Stable, "2.0.0");

        assert_eq!(
            select(&document, Channel::Stable, "2.0.2"),
            Ok(Selection::Update)
        );
    }

    #[test]
    fn a_malformed_version_is_refused_with_its_field() {
        let document = document("2.0", Channel::Stable, "2.0.0");

        assert_eq!(
            select(&document, Channel::Stable, "1.0.0"),
            Err(ReleaseError::Version {
                field: VersionField::Release,
                value: "2.0".to_owned(),
            })
        );
    }
}
