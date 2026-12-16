//! The bundle stager (`stage`): `release_bundle/stage.rs`.
//!
//! Split from `release_bundle.rs`: the body is unchanged and the parent re-exports
//! `stage`, so the CLI path stays as it was.

use super::*;

/// Stage a complete bundle and self-verify it, writing READY last (Python `stage()`).
pub fn stage(args: &StageArgs) -> Result<()> {
    let bundle = &args.bundle;
    require_cli_pin_pair(bundle, PinRole::Writer)?;
    let mut facts = metadata_value(bundle)?;
    let out = &bundle.out;
    let out_empty_or_absent = !out.exists()
        || (out.is_dir()
            && std::fs::read_dir(out)
                .map(|mut d| d.next().is_none())
                .unwrap_or(false));
    require(out_empty_or_absent, "output collision; refusing overwrite")?;
    let resolved_inputs: Vec<PathBuf> = args.inputs.iter().map(|p| resolve_lenient(p)).collect();
    let unique: BTreeSet<&PathBuf> = resolved_inputs.iter().collect();
    require(unique.len() == ROLES.len(), "artifact input collision")?;
    let resolved_out = resolve_lenient(out);
    for path in &args.inputs {
        require(
            record(path)?.bytes > 0,
            format!("empty artifact: {}", base_name(path)),
        )?;
        require(
            !is_inside(&resolve_lenient(path), &resolved_out),
            "input is inside destination",
        )?;
    }
    for (seed, expected_pubkey) in [
        (&args.launcher_seed, &bundle.launcher_pubkey),
        (&args.release_seed, &bundle.release_pubkey),
    ] {
        require(
            !is_inside(&resolve_lenient(seed), &resolved_out),
            "seed is inside destination",
        )?;
        let derived = run_signer(
            &bundle.signer,
            "pubkey",
            &["--key-file".to_string(), path_text(seed)],
        )?;
        require(derived == *expected_pubkey, "seed/public key mismatch")?;
    }
    if !out.exists() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(out)?;
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir(out)?;
        }
    }
    let layout = layout(&bundle.version, &bundle.channel);
    for (index, (role, name)) in layout.artifacts.iter().enumerate() {
        let mut src = std::fs::File::open(&args.inputs[index])?;
        let mut dst = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(out.join(name))?;
        std::io::copy(&mut src, &mut dst)?;
        let seed = if role_is_linux(role) {
            &args.release_seed
        } else {
            &args.launcher_seed
        };
        sign_sidecar(bundle, name, seed)?;
    }
    let device_artifact = layout
        .artifacts
        .iter()
        .find(|(role, _)| *role == "device")
        .expect("layout has device")
        .1
        .clone();
    run_signer(
        &bundle.signer,
        "sign",
        &[
            "--key-file".to_string(),
            path_text(&args.release_seed),
            "--artifact".to_string(),
            path_text(&out.join(&device_artifact)),
            "--version".to_string(),
            bundle.version.clone(),
            "--channel".to_string(),
            bundle.channel.clone(),
            "--url".to_string(),
            format!("{}/{device_artifact}", bundle.mirror),
            "--min-version".to_string(),
            bundle.min_version.clone(),
            "--out".to_string(),
            path_text(&out.join(&layout.doc)),
        ],
    )?;
    sign_sidecar(bundle, &layout.doc, &args.release_seed)?;
    {
        let facts_map = facts.as_object_mut().expect("metadata object");
        let mut artifacts = Map::new();
        for (role, name) in &layout.artifacts {
            artifacts.insert(role.to_string(), Value::String(name.clone()));
        }
        facts_map.insert("artifacts".to_string(), Value::Object(artifacts));
        let mut files = Map::new();
        for name in &layout.files {
            files.insert(name.clone(), record(&out.join(name))?.to_value());
        }
        facts_map.insert("files".to_string(), Value::Object(files));
    }
    write_new(
        &out.join(INVENTORY),
        &format!("{}\n", sorted_pretty(&facts)),
    )?;
    sign_sidecar(bundle, INVENTORY, &args.release_seed)?;
    let mut immutable = layout.files.clone();
    immutable.insert(INVENTORY.to_string());
    immutable.insert(INVENTORY_SIG.to_string());
    write_new(&out.join(SUMS), &sums_text(out, &immutable)?)?;
    let ready_text = verify(bundle)?;
    write_new(&out.join(READY), &ready_text)?;
    Ok(())
}
