//! The bundle verifier (`verify`): `release_bundle/verify.rs`.
//!
//! Split from `release_bundle.rs`: the body is unchanged and the parent re-exports
//! `verify`, so the CLI path stays as it was.

use super::*;

/// Verify a staged bundle; on success return the READY text (sha256 of SHA256SUMS + `\n`).
/// Tooling comparison precedes the first signer call, exactly as in the Python reader.
pub fn verify(bundle: &BundleArgs) -> Result<String> {
    require_cli_pin_pair(bundle, PinRole::Reader)?;
    let expected = metadata_value(bundle)?;
    let layout = layout(&bundle.version, &bundle.channel);
    require(bundle.out.is_dir(), "bundle directory is missing")?;
    let mut immutable = layout.files.clone();
    immutable.insert(INVENTORY.to_string());
    immutable.insert(INVENTORY_SIG.to_string());
    let actual: BTreeSet<String> = std::fs::read_dir(&bundle.out)?
        .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<std::result::Result<BTreeSet<String>, std::io::Error>>()?;
    let mut with_sums = immutable.clone();
    with_sums.insert(SUMS.to_string());
    let mut with_ready = with_sums.clone();
    with_ready.insert(READY.to_string());
    require(
        actual == with_sums || actual == with_ready,
        "bundle file set differs",
    )?;
    for name in &actual {
        record(&bundle.out.join(name))?;
    }
    let inventory = read_json(&bundle.out.join(INVENTORY))?;
    let expected_keys: BTreeSet<String> = expected
        .as_object()
        .expect("metadata builds an object")
        .keys()
        .cloned()
        .collect();
    let inventory_keys: BTreeSet<String> = inventory
        .as_object()
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default();
    let mut wanted_keys = expected_keys.clone();
    wanted_keys.insert("artifacts".to_string());
    wanted_keys.insert("files".to_string());
    require(
        inventory.is_object() && inventory_keys == wanted_keys,
        "inventory schema differs",
    )?;
    // Tooling first: no signer capability is consulted before this comparison.
    require(
        get(&inventory, "tooling") == Some(&expected_tooling(bundle)?),
        "recorded tooling pins differ: the CLI bytes or the release source pins are not the ones this bundle names",
    )?;
    verify_artifact(bundle, INVENTORY, &bundle.release_pubkey)?;
    for (key, value) in expected.as_object().expect("object") {
        if key != "tooling" {
            require(
                get(&inventory, key) == Some(value),
                "inventory source/version/channel/mirror differs",
            )?;
        }
    }
    let artifacts_value = {
        let mut map = Map::new();
        for (role, name) in &layout.artifacts {
            map.insert(role.to_string(), Value::String(name.clone()));
        }
        Value::Object(map)
    };
    let files_object = get(&inventory, "files").and_then(Value::as_object);
    let files_match = files_object
        .is_some_and(|map| map.keys().cloned().collect::<BTreeSet<String>>() == layout.files);
    require(
        get(&inventory, "artifacts") == Some(&artifacts_value) && files_match,
        "inventory is incomplete",
    )?;
    let files_map = files_object.expect("checked above");
    for name in &layout.files {
        let rec = record(&bundle.out.join(name))?;
        require(
            files_map.get(name) == Some(&rec.to_value()),
            format!("changed bytes or length: {name}"),
        )?;
    }
    let device_artifact = layout
        .artifacts
        .iter()
        .find(|(role, _)| *role == "device")
        .expect("layout has device")
        .1
        .clone();
    for (role, name) in &layout.artifacts {
        let public = if role_is_linux(role) {
            &bundle.release_pubkey
        } else {
            &bundle.launcher_pubkey
        };
        verify_artifact(bundle, name, public)?;
    }
    verify_artifact(bundle, &layout.doc, &bundle.release_pubkey)?;
    run_signer(
        &bundle.signer,
        "verify-document",
        &[
            "--document".to_string(),
            path_text(&bundle.out.join(&layout.doc)),
            "--public-key".to_string(),
            bundle.release_pubkey.clone(),
            "--version".to_string(),
            bundle.version.clone(),
            "--channel".to_string(),
            bundle.channel.clone(),
        ],
    )?;
    let document = read_json(&bundle.out.join(&layout.doc))?;
    let mut policy = Map::new();
    policy.insert(
        "artifactUrl".to_string(),
        Value::String(format!("{}/{device_artifact}", bundle.mirror)),
    );
    policy.insert("channel".to_string(), Value::String(bundle.channel.clone()));
    policy.insert(
        "minVersion".to_string(),
        Value::String(bundle.min_version.clone()),
    );
    policy.insert(
        "sha256".to_string(),
        Value::String(record(&bundle.out.join(&device_artifact))?.sha256),
    );
    policy.insert("version".to_string(), Value::String(bundle.version.clone()));
    // Python evaluates document[k] per policy key (KeyError on a missing key) before the
    // schema-set comparison; preserve that refusal shape.
    for (key, value) in &policy {
        match get(&document, key) {
            Some(actual) if actual == value => {}
            Some(_) => return fail("update document policy differs"),
            None => {
                if document.is_object() {
                    return fail(format!("'{key}'"));
                }
                return fail("update document policy differs");
            }
        }
    }
    let mut wanted_doc_keys: BTreeSet<String> = policy.keys().cloned().collect();
    for extra in ["issuedAtMs", "artifactSignature", "signature"] {
        wanted_doc_keys.insert(extra.to_string());
    }
    let doc_keys: BTreeSet<String> = document
        .as_object()
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default();
    require(
        document.is_object() && doc_keys == wanted_doc_keys,
        "update document schema differs",
    )?;
    let issued_ok = get(&document, "issuedAtMs")
        .is_some_and(|v| v.as_u64().is_some_and(|n| n > 0) || v.as_i64().is_some_and(|n| n > 0));
    require(issued_ok, "invalid document issue time")?;
    for key in ["artifactSignature", "signature"] {
        let shape_ok = get(&document, key)
            .and_then(Value::as_str)
            .is_some_and(|s| is_lower_hex(s, 128));
        require(shape_ok, "invalid update signature shape")?;
    }
    let sums = std::fs::read_to_string(bundle.out.join(SUMS))?;
    require(
        sums == sums_text(&bundle.out, &immutable)?,
        "checksum closure differs",
    )?;
    let ready_text = format!("{}\n", record(&bundle.out.join(SUMS))?.sha256);
    let ready_path = bundle.out.join(READY);
    if ready_path.exists() {
        require(
            std::fs::read_to_string(&ready_path)? == ready_text,
            "READY checksum pin differs",
        )?;
    }
    Ok(ready_text)
}
