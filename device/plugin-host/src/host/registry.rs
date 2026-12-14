//! The plugin registry file: the row and file shapes, where it lives, and the helpers that
//! validate and persist it.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use summrise_core::plugins::PluginManifest;

/// The registry file under the data directory.
const REGISTRY_FILE: &str = "plugins.json";

/// The registry file's schema version. A file this build does not know is not started.
const REGISTRY_VERSION: u32 = 1;

/// One registry row: the manifest as installed, where it lives, and when it was installed.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct PluginRecord {
    pub(super) manifest: PluginManifest,
    pub(super) path: String,
    pub(super) installed_at_ms: u64,
}

/// `<data>/plugins.json`.
#[derive(Debug, Serialize, Deserialize)]
struct RegistryFile {
    version: u32,
    plugins: Vec<PluginRecord>,
}

/// Where the registry lives: `<data>/plugins.json`.
fn registry_path(data_dir: &Path) -> PathBuf {
    data_dir.join(REGISTRY_FILE)
}

/// Read and validate the registry. Missing is normal; a bad file is a log line and an empty host.
pub(super) fn load_registry(data_dir: &Path) -> (Vec<PluginRecord>, Option<String>) {
    let path = registry_path(data_dir);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return (
                Vec::new(),
                Some("no plugins registered; plugins.json is absent".to_owned()),
            );
        }
        Err(error) => {
            return (
                Vec::new(),
                Some(format!(
                    "the plugin registry {} is unreadable: {error}; no plugins were loaded",
                    path.display()
                )),
            );
        }
    };
    let file: RegistryFile = match serde_json::from_str(&text) {
        Ok(file) => file,
        Err(error) => {
            return (
                Vec::new(),
                Some(format!(
                    "the plugin registry {} is not valid JSON: {error}; no plugins were loaded",
                    path.display()
                )),
            );
        }
    };
    if file.version != REGISTRY_VERSION {
        return (
            Vec::new(),
            Some(format!(
                "the plugin registry {} is version {}; this build reads version {}; no plugins were loaded",
                path.display(),
                file.version,
                REGISTRY_VERSION
            )),
        );
    }

    let mut records = Vec::new();
    let mut namespaces = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut note = None;
    for record in file.plugins {
        if let Err(error) = record.manifest.check() {
            note = Some(format!(
                "a recorded plugin was refused on load: {error}; it was skipped"
            ));
            continue;
        }
        if !namespaces.insert(record.manifest.namespace.clone())
            || !ids.insert(record.manifest.id.clone())
        {
            note = Some(format!(
                "the plugin registry names {} twice; the duplicate was skipped",
                record.manifest.namespace
            ));
            continue;
        }
        records.push(record);
    }
    (records, note)
}

/// Write the registry atomically: a random sibling, fsync, rename. Sorted by namespace.
pub(super) fn persist(data_dir: &Path, records: &[PluginRecord]) -> io::Result<()> {
    let mut sorted: Vec<PluginRecord> = records.to_vec();
    sorted.sort_by(|left, right| {
        left.manifest
            .namespace
            .cmp(&right.manifest.namespace)
            .then_with(|| left.manifest.id.cmp(&right.manifest.id))
    });
    let file = RegistryFile {
        version: REGISTRY_VERSION,
        plugins: sorted,
    };
    let text = serde_json::to_string_pretty(&file).map_err(io::Error::other)?;
    let path = registry_path(data_dir);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let (temporary, mut handle) = crate::fsutil::create_new_sibling(&path)?;
    let write = (|| -> io::Result<()> {
        handle.write_all(text.as_bytes())?;
        handle.write_all(b"\n")?;
        handle.sync_all()
    })();
    if let Err(error) = write {
        drop(handle);
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    drop(handle);
    if let Err(error) = fs::rename(&temporary, &path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}
