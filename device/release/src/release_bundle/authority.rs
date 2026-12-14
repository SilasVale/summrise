//! The authority receipt validator (`authority`): `release_bundle/authority.rs`.
//!
//! Split from `release_bundle.rs`: the body is unchanged and the parent re-exports
//! `authority`, so the CLI path stays as it was.

use super::*;

/// Validate the five authority receipts (and the optional draft-asset trio) agree.
pub fn authority(args: &AuthorityArgs) -> Result<()> {
    let main = read_json(&args.main)?;
    let tag = read_json(&args.tag_receipt)?;
    let ci = read_json(&args.ci)?;
    let installer = read_json(&args.installer)?;
    let inventory = read_json(&args.inventory)?;
    require(
        [
            main.is_object(),
            tag.is_object(),
            ci.is_object(),
            installer.is_object(),
            inventory.is_object(),
        ]
        .iter()
        .all(|b| *b),
        "authority receipt is not an object",
    )?;
    require(
        is_lower_hex(&args.source_sha, 40) && args.checkout_sha == args.source_sha,
        "authority checkout/source SHA differs",
    )?;
    let source = Value::String(args.source_sha.clone());
    require(
        field(&main, "sha") == source
            && field(&tag, "sha") == source
            && field(&ci, "head_sha") == source
            && field(&installer, "head_sha") == source
            && field(&inventory, "sourceSha") == source,
        "authority source SHA differs",
    )?;
    require(
        args.tag == format!("v{}", args.version)
            && field(&inventory, "version") == Value::String(args.version.clone())
            && field(&inventory, "channel") == Value::String(args.channel.clone()),
        "authority tag/version/channel differs",
    )?;
    let ci_expectations: [(&str, &str); 5] = [
        ("head_branch", "main"),
        ("event", "push"),
        ("path", ".github/workflows/ci.yml"),
        ("status", "completed"),
        ("conclusion", "success"),
    ];
    require(
        ci_expectations
            .iter()
            .all(|(k, v)| field(&ci, k) == Value::String((*v).to_string())),
        "authority exact main CI is not successful",
    )?;
    let installer_event_ok = matches!(
        field(&installer, "event"),
        Value::String(ref e) if e == "push" || e == "workflow_dispatch"
    );
    require(
        json_python_str(&field(&installer, "id")) == args.installer_run_id
            && field(&installer, "head_branch") == Value::String(args.tag.clone())
            && field(&installer, "path")
                == Value::String(".github/workflows/installer.yml".to_string())
            && installer_event_ok,
        "authority installer identity differs",
    )?;
    let run_state = (field(&installer, "status"), field(&installer, "conclusion"));
    require(
        run_state == (Value::String("in_progress".to_string()), Value::Null)
            || run_state
                == (
                    Value::String("completed".to_string()),
                    Value::String("success".to_string()),
                ),
        "authority installer run failed or is not running",
    )?;
    let receipts = (&args.release_before, &args.release_after, &args.bundle);
    let any = receipts.0.is_some() || receipts.1.is_some() || receipts.2.is_some();
    let all = receipts.0.is_some() && receipts.1.is_some() && receipts.2.is_some();
    require(
        !any || all,
        "authority asset receipt arguments are incomplete",
    )?;
    if all {
        let snapshots = [
            read_json(receipts.0.as_ref().expect("checked above"))?,
            read_json(receipts.1.as_ref().expect("checked above"))?,
        ];
        let bundle_dir = receipts.2.as_ref().expect("checked above");
        let mut local: BTreeMap<String, u64> = BTreeMap::new();
        for entry in std::fs::read_dir(bundle_dir)? {
            let path = entry?.path();
            local.insert(base_name(&path), record(&path)?.bytes);
        }
        let mut identities: Vec<BTreeMap<String, (Value, Value)>> = Vec::new();
        for snapshot in &snapshots {
            require(
                field(snapshot, "isDraft") == Value::Bool(true)
                    && field(snapshot, "tagName") == Value::String(args.tag.clone()),
                "authority release is not the expected draft",
            )?;
            let assets: Vec<Value> = match get(snapshot, "assets") {
                None => Vec::new(),
                Some(Value::Array(items)) => items.clone(),
                Some(_) => return fail("authority draft file set or sizes differ"),
            };
            let mut found: BTreeMap<String, (Value, Value)> = BTreeMap::new();
            for asset in &assets {
                for key in ["name", "id", "size"] {
                    if !asset.is_object() {
                        return fail("authority draft file set or sizes differ");
                    }
                    if get(asset, key).is_none() {
                        return fail(format!("'{key}'"));
                    }
                }
                let name = match get(asset, "name") {
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => return fail("'name'"),
                };
                found.insert(
                    name,
                    (
                        get(asset, "id").cloned().unwrap_or(Value::Null),
                        get(asset, "size").cloned().unwrap_or(Value::Null),
                    ),
                );
            }
            let distinct_ids: BTreeSet<String> =
                found.values().map(|(id, _)| id.to_string()).collect();
            let sizes_match = {
                let found_sizes: BTreeMap<String, Value> = found
                    .iter()
                    .map(|(k, (_, size))| (k.clone(), size.clone()))
                    .collect();
                let local_values: BTreeMap<String, Value> = local
                    .iter()
                    .map(|(k, size)| (k.clone(), Value::from(*size)))
                    .collect();
                found_sizes == local_values
            };
            require(
                found.len() == assets.len()
                    && distinct_ids.len() == assets.len()
                    && sizes_match
                    && local.values().all(|size| *size > 0),
                "authority draft file set or sizes differ",
            )?;
            identities.push(found);
        }
        require(
            identities[0] == identities[1],
            "authority draft asset identities changed",
        )?;
    }
    Ok(())
}
