//! The fixture key: the RFC 8032 test keys the build embeds, and the signing helpers.

use super::*;

pub(crate) fn decode_hex32(hex: &str) -> [u8; 32] {
    assert_eq!(hex.len(), 64, "a fixture key is 32 bytes of hex: {hex:?}");
    let mut bytes = [0u8; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16)
            .unwrap_or_else(|_| panic!("the fixture key is not hex: {hex:?}"));
    }
    bytes
}

pub(crate) fn launcher_signing_key() -> SigningKey {
    SigningKey::from_bytes(&decode_hex32(FIXTURE_LAUNCHER_SEED_HEX))
}

pub(crate) fn release_signing_key() -> SigningKey {
    SigningKey::from_bytes(&decode_hex32(FIXTURE_RELEASE_SEED_HEX))
}

/// Was a launcher key supplied at build time at all? `option_env!` is this crate's compile-time
/// seam, the same one the launcher uses, so this is the test's view of the launcher's own key.
pub(crate) fn launcher_key_was_configured() -> bool {
    option_env!("SUMMRISE_LAUNCHER_PUBKEY").is_some()
}

/// Is the launcher's embedded key the launcher fixture key? A build with a *different* key is a
/// misconfiguration, not a skip: the seed sidecars below would be refused and the failure would look
/// like a product bug.
pub(crate) fn fixture_key_is_embedded() -> bool {
    LAUNCHER_PUBKEY_HEX.eq_ignore_ascii_case(FIXTURE_LAUNCHER_PUBKEY_HEX)
}

/// Panic unless THIS build can verify the two fixtures' signatures — and prove both binaries carry
/// the fixture key each one needs, not merely a key that some other configuration produced.
///
/// The launcher is checked directly through its public const for the launcher key. The device is a
/// binary with no library target, so its release key has no const this test can import; the
/// equivalent fact is behavioural: a release document signed with the release key must fail at the
/// *digest* check, which is reachable only after a successful signature check with that key.
pub(crate) fn require_fixture_key() {
    assert!(
        launcher_key_was_configured(),
        "this launcher was built without a launcher key, so it cannot verify a seed sidecar. \
         Rebuild with SUMMRISE_LAUNCHER_PUBKEY={FIXTURE_LAUNCHER_PUBKEY_HEX} and \
         SUMMRISE_RELEASE_PUBKEY={FIXTURE_RELEASE_PUBKEY_HEX} (the CI Windows job sets two \
         different keys)."
    );
    assert!(
        fixture_key_is_embedded(),
        "the launcher embedded {LAUNCHER_PUBKEY_HEX}, which is not the launcher fixture key \
         {FIXTURE_LAUNCHER_PUBKEY_HEX}. Rebuild with \
         SUMMRISE_LAUNCHER_PUBKEY={FIXTURE_LAUNCHER_PUBKEY_HEX}."
    );
    assert_eq!(
        hex_encode(launcher_signing_key().verifying_key().as_bytes()),
        FIXTURE_LAUNCHER_PUBKEY_HEX,
        "the launcher fixture seed and public key have drifted apart"
    );
    assert_eq!(
        hex_encode(release_signing_key().verifying_key().as_bytes()),
        FIXTURE_RELEASE_PUBKEY_HEX,
        "the release fixture seed and public key have drifted apart"
    );
    assert_ne!(
        FIXTURE_LAUNCHER_PUBKEY_HEX, FIXTURE_RELEASE_PUBKEY_HEX,
        "the two key seams must use different fixture keys, or this lane cannot see C1"
    );

    // The device's half of the release-key seam. The paths are deliberately fresh and the manifest
    // is signed over bytes the artifact does not contain, so the ONLY way to reach the digest
    // refusal is a successful signature check with the release public key.
    let dir = TempDir::new("device-key");
    let artifact = dir.join("artifact.exe");
    let manifest_path = dir.join("release.json");
    let install = dir.join("install");
    fs::write(&artifact, b"an artifact the manifest does not describe")
        .expect("write the key probe's artifact");
    let manifest = signed_manifest(
        UPDATED_VERSION,
        "stable",
        b"the bytes the manifest describes",
        BASELINE_VERSION,
    );
    write_manifest(&manifest_path, &manifest);

    let output = Command::new(device_exe())
        .arg("--stage")
        .arg(&artifact)
        .arg(&manifest_path)
        .arg("--install")
        .arg(&install)
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|error| panic!("cannot run summrise-device --stage: {error}"));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "the device must refuse the key probe with the usual staging failure; stderr was:\n{stderr}"
    );
    assert!(
        stderr.contains("does not hash to the manifest's sha256"),
        "the device did not verify a release-key signature: it stopped before the digest check. \
         Rebuild the device with SUMMRISE_RELEASE_PUBKEY={FIXTURE_RELEASE_PUBKEY_HEX}. \
         stderr was:\n{stderr}"
    );
    assert!(
        !staged_exe(&install).exists(),
        "a refused stage must not write the canonical pair"
    );
}

/// The operator-only `--apply` test drives a console install, not the product's SCM service. If the
/// service is installed, `--apply` would stop and start *that* install instead of the fixture, so
/// the precondition is asserted rather than silently skipped: the CI runner has no product service,
/// and a host that does must not run this test by accident.
pub(crate) fn require_no_product_service() {
    let query = sc(&["query", SERVICE_NAME_FOR_PRODUCT]);
    assert!(
        !query.status.success(),
        "this test proves the console-install `--apply` path; {SERVICE_NAME_FOR_PRODUCT} is \
         installed on this host, and the operator path would touch it instead of the fixture. Run \
         this test on a host without the product service (the CI Windows runner)."
    );
}

/// The sidecar the launcher accepts as a **seed/baseline**: a launcher-key signature over exactly
/// `version\nchannel\nsha256` (design §4.4). This is the same shape the app's stager writes; the
/// test crafts the baseline's directly because an installer, not the app, writes the first
/// generation.
pub(crate) fn signed_sidecar(version: &str, channel: &str, sha256: &str) -> Sidecar {
    let message = format!("{version}\n{channel}\n{sha256}");
    let signature = launcher_signing_key().sign(message.as_bytes());
    Sidecar {
        version: version.to_owned(),
        channel: channel.to_owned(),
        sha256: sha256.to_owned(),
        signature: hex_encode(&signature.to_bytes()),
    }
}

/// The sidecar an **update** carries: signed by the release key, the one the app verified the
/// manifest with. The launcher's staged check must accept this and refuse the launcher-key shape.
pub(crate) fn release_signed_sidecar(version: &str, channel: &str, sha256: &str) -> Sidecar {
    let message = format!("{version}\n{channel}\n{sha256}");
    let signature = release_signing_key().sign(message.as_bytes());
    Sidecar {
        version: version.to_owned(),
        channel: channel.to_owned(),
        sha256: sha256.to_owned(),
        signature: hex_encode(&signature.to_bytes()),
    }
}

/// The manifest `summrise-device --stage` consumes (design §6): the same signed message, plus the
/// minimum version the stager applies after the signature and digest. Signed with the release key,
/// because that is the key the device trusts for updates.
pub(crate) fn signed_manifest(
    version: &str,
    channel: &str,
    bytes: &[u8],
    min_version: &str,
) -> Manifest {
    let sha256 = sha256_bytes(bytes);
    let message = format!("{version}\n{channel}\n{sha256}");
    let signature = release_signing_key().sign(message.as_bytes());
    Manifest {
        version: version.to_owned(),
        channel: channel.to_owned(),
        sha256,
        signature: hex_encode(&signature.to_bytes()),
        min_version: min_version.to_owned(),
    }
}

pub(crate) fn write_manifest(path: &Path, manifest: &Manifest) {
    let document = serde_json::to_vec_pretty(manifest).expect("a release manifest serializes");
    fs::write(path, document)
        .unwrap_or_else(|error| panic!("cannot write the manifest {}: {error}", path.display()));
}

/// The release document `summrise-device --check-update` fetches (design §4.4, §6): the policy the
/// device verifies, the artifact's URL and the stager's older three-part signature.
///
/// The product parses this shape with `deny_unknown_fields` and `rename_all = "camelCase"`, so a
/// field spelled differently here is a refusal by name rather than a fact both sides quietly
/// dropped. Signing it here (instead of calling the release tool) is deliberate: the lane must
/// exercise the downloader's verifier, not a document the verifier's own crate produced.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReleaseFixture {
    pub(crate) version: String,
    pub(crate) channel: String,
    pub(crate) sha256: String,
    pub(crate) artifact_url: String,
    pub(crate) min_version: String,
    pub(crate) issued_at_ms: u64,
    pub(crate) artifact_signature: String,
    pub(crate) signature: String,
}

pub(crate) fn signed_release(
    version: &str,
    channel: &str,
    artifact_url: &str,
    bytes: &[u8],
    min_version: &str,
) -> ReleaseFixture {
    let sha256 = sha256_bytes(bytes);
    let issued_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0);
    // The device verifies two signatures: the policy message over every fact it acts on, and the
    // stager's older three-part artifact message. The lane signs both with the release key — the
    // key the device embeds and the launcher's staged check must use.
    let artifact_message = format!("{version}\n{channel}\n{sha256}");
    let policy_message =
        format!("{version}\n{channel}\n{sha256}\n{artifact_url}\n{min_version}\n{issued_at_ms}");
    let artifact_signature = release_signing_key().sign(artifact_message.as_bytes());
    let signature = release_signing_key().sign(policy_message.as_bytes());
    ReleaseFixture {
        version: version.to_owned(),
        channel: channel.to_owned(),
        sha256,
        artifact_url: artifact_url.to_owned(),
        min_version: min_version.to_owned(),
        issued_at_ms,
        artifact_signature: hex_encode(&artifact_signature.to_bytes()),
        signature: hex_encode(&signature.to_bytes()),
    }
}
