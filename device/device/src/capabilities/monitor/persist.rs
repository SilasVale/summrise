//! The on-disk side: the target list file, its load with quarantine, and the event log.
//!
//! Split from `monitor.rs` (third cut, second half). `super::*` brings the parent imports and
//! the model.

use super::*;

/// The file, under `<data>`, the target list is persisted to.
pub(crate) const MONITORS_FILE: &str = "monitors.json";

/// The device's audit/event log. A quarantine is recorded here, beside the call records.
pub(crate) const EVENTS_FILE: &str = "events.jsonl";
pub(crate) enum LoadOutcome {
    Loaded(Vec<Target>),
    /// The file exists and is not a target list this build understands.
    Corrupt(String),
    /// The file could not be read at all.
    Unreadable(io::Error),
}

pub(crate) fn load(path: &Path, limits: Limits) -> LoadOutcome {
    match fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<Persisted>(&bytes) {
            Ok(document) => match normalize_loaded(document.targets, limits) {
                Ok(targets) => LoadOutcome::Loaded(targets),
                Err(reason) => LoadOutcome::Corrupt(reason),
            },
            Err(error) => LoadOutcome::Corrupt(format!("not a target list: {error}")),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => LoadOutcome::Loaded(Vec::new()),
        Err(error) => LoadOutcome::Unreadable(error),
    }
}

/// Validate every persisted target with the same rules `monitor.add` uses.
///
/// One bad row quarantines the file instead of silently dropping that row: a target list that
/// disagrees with itself is not something the registry can repair by guessing which half is true.
fn normalize_loaded(targets: Vec<Target>, limits: Limits) -> Result<Vec<Target>, String> {
    if targets.len() > limits.max_targets {
        return Err(format!(
            "the file holds {} targets; the cap is {}",
            targets.len(),
            limits.max_targets
        ));
    }
    let mut seen = std::collections::HashSet::new();
    let mut normalized = Vec::with_capacity(targets.len());
    for stored in targets {
        let id = stored.id.clone();
        let spec = TargetSpec {
            kind: stored.kind,
            host: stored.host,
            port: stored.port,
            path: stored.path,
            expect: stored.expect,
            interval_ms: stored.interval_ms,
        };
        let target =
            target_from_spec(spec, limits).map_err(|error| format!("target {id:?}: {error}"))?;
        if target.id != id {
            return Err(format!(
                "target {id:?} names {:?}; the id and the address disagree",
                target.id
            ));
        }
        if !seen.insert(target.id.clone()) {
            return Err(format!("target {id:?} appears more than once"));
        }
        normalized.push(target);
    }
    Ok(normalized)
}

/// Write the target list atomically: a random sibling, fsync, then the rename that commits it.
pub(crate) fn save(path: &Path, targets: &[Target]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec(&Persisted {
        targets: targets.to_vec(),
    })
    .map_err(io::Error::other)?;
    let (temporary, mut file) = create_new_sibling(path)?;
    if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    drop(file);
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

/// Move a corrupt file aside. `None` means the rename failed; the registry still starts empty.
pub(crate) fn quarantine(path: &Path) -> Option<PathBuf> {
    let mut name = path.as_os_str().to_owned();
    name.push(".bad");
    let quarantined = PathBuf::from(name);
    // On Windows a rename over an existing file fails; replacing the previous evidence is the
    // honest choice, because this file is the evidence for the CURRENT start.
    let _ = fs::remove_file(&quarantined);
    match fs::rename(path, &quarantined) {
        Ok(()) => Some(quarantined),
        Err(error) => {
            eprintln!(
                "summrise-device: could not quarantine {} ({error}); the registry starts empty",
                path.display()
            );
            None
        }
    }
}

/// Append one event to the device's event log.
///
/// A quarantine happens before the MCP service starts, so a synchronous append is enough here; a
/// failed write is reported and never stops the device from starting.
pub(crate) fn record_event(path: &Path, event: serde_json::Value) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut line = event.to_string();
    line.push('\n');
    match fs::OpenOptions::new().create(true).append(true).open(path) {
        Ok(mut file) => {
            if let Err(error) = file.write_all(line.as_bytes()) {
                eprintln!(
                    "summrise-device: could not record a monitor event in {}: {error}",
                    path.display()
                );
            }
        }
        Err(error) => eprintln!(
            "summrise-device: could not record a monitor event in {}: {error}",
            path.display()
        ),
    }
}
