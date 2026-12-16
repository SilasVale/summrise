//! Release metadata validation: `release_bundle/metadata.rs`.
//!
//! Split from `release_bundle.rs`: the bodies are unchanged and the parent imports the
//! metadata and sidecar-name helpers the layout, signing, verify and stage code reads.

use super::*;

fn valid_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.bytes().all(|b| b.is_ascii_digit())
                && (p.len() == 1 || !p.starts_with('0'))
        })
}

fn valid_loose_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn valid_mirror(mirror: &str) -> bool {
    if mirror.chars().any(char::is_whitespace) || mirror.ends_with('/') {
        return false;
    }
    match ::url::Url::parse(mirror) {
        Ok(url) => {
            // Loopback HTTP is allowed for local rehearsal; every other base must be HTTPS.
            let loopback = url
                .host_str()
                .is_some_and(|h| h == "localhost" || h == "::1" || h.starts_with("127."));
            (url.scheme() == "https" || (url.scheme() == "http" && loopback))
                && url.host_str().is_some_and(|h| !h.is_empty())
                && url.username().is_empty()
                && url.password().is_none_or(|p| p.is_empty())
                && url.query().is_none_or(|q| q.is_empty())
                && url.fragment().is_none_or(|f| f.is_empty())
        }
        Err(_) => false,
    }
}

/// Python `metadata()`: validate the seven facts and attach the live tooling pins.
pub(super) fn metadata_value(bundle: &BundleArgs) -> Result<Value> {
    require(valid_version(&bundle.version), "invalid version")?;
    require(
        valid_loose_version(&bundle.min_version),
        "invalid minimum version",
    )?;
    require(
        bundle.channel == "stable" || bundle.channel == "canary",
        "invalid channel",
    )?;
    require(
        is_lower_hex(&bundle.source_sha, 40),
        "source SHA must be exact lowercase 40-hex commit",
    )?;
    require(
        is_lower_hex(&bundle.launcher_pubkey, 64) && is_lower_hex(&bundle.release_pubkey, 64),
        "invalid public key",
    )?;
    require(
        valid_mirror(&bundle.mirror),
        "mirror must be an HTTPS base without credentials/query/fragment/trailing slash",
    )?;
    require(
        !is_symlink(&bundle.out),
        "output directory must not be a symlink",
    )?;
    let mut map = Map::new();
    map.insert("channel".to_string(), Value::String(bundle.channel.clone()));
    map.insert(
        "minVersion".to_string(),
        Value::String(bundle.min_version.clone()),
    );
    map.insert("mirror".to_string(), Value::String(bundle.mirror.clone()));
    map.insert("schema".to_string(), Value::from(1));
    map.insert(
        "sourceSha".to_string(),
        Value::String(bundle.source_sha.clone()),
    );
    map.insert("tooling".to_string(), tooling_value(&tooling_of(bundle)?));
    map.insert("version".to_string(), Value::String(bundle.version.clone()));
    Ok(Value::Object(map))
}

pub(super) fn sidecar_name(name: &str) -> String {
    // Canonical release convention: `.exe`/`.zip`/`.json` replace their extension; extensionless
    // Linux names append `.sidecar.json` (their version contains dots, so `with_suffix` would
    // eat the `-linux-x86_64` tail).
    for extension in [".exe", ".zip", ".json"] {
        if let Some(stem) = name.strip_suffix(extension) {
            return format!("{stem}.sidecar.json");
        }
    }
    format!("{name}.sidecar.json")
}
