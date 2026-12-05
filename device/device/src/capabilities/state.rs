//! `state`: the implementation of `summrise_core::capabilities::state`. The document is the device's
//! own store; this module is the readiness answer and the event tail the page draws.

use serde_json::{json, Map, Value};

use crate::mcp::ToolError;
use crate::store::{Store, EVENT_TAIL};
use summrise_core::capabilities::state::CAPABILITY;

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    CAPABILITY.tools.iter().map(|tool| tool.name)
}

/// Read the device's own state document.
pub fn call(
    tool: &str,
    _arguments: Map<String, Value>,
    store: &Store,
    version: &str,
    bus: Option<&summrise_bus::Bus>,
) -> Result<String, ToolError> {
    match tool {
        "state.get" => {
            // A poisoned document is the failure this tool exists to make visible, so it is a
            // successful call carrying `poisoned: true` and a null state, not an error the console
            // would render as "the device is offline".
            let (state, health) = match store.load() {
                Ok(state) => (
                    json!(state),
                    json!({
                        "status": "ok",
                        "version": version,
                        "pid": std::process::id(),
                        "poisoned": false,
                    }),
                ),
                Err(error) => (
                    Value::Null,
                    json!({
                        "status": "degraded",
                        "version": version,
                        "pid": std::process::id(),
                        "poisoned": true,
                        "reason": format!("state: {error}"),
                    }),
                ),
            };
            // Best-effort: the document still answers when the log cannot be read, but the field is
            // `null` — "the device cannot say" — not `[]`, which would claim it recorded nothing.
            let events = match store.tail_events(EVENT_TAIL) {
                Ok(events) => json!(events),
                Err(_) => Value::Null,
            };
            // Additive: the structured update lifecycle is a filtered view of the same event log.
            let update_events = match store.tail_update_events("update.", EVENT_TAIL) {
                Ok(events) => json!(events),
                Err(_) => Value::Null,
            };
            // B1: the closed-set forward lifecycle tail, read from the SAME log with the generalised
            // prefix reader. `null` still means "could not read", never "nothing was recorded".
            let forward_events = match store.tail_events_with_prefix("forward.", EVENT_TAIL) {
                Ok(events) => json!(events),
                Err(_) => Value::Null,
            };
            // The record's facts are the device page's answer to "is my history here": where it
            // lives, how big it is, and the sequence bounds. `null` on a process with no record,
            // never an invented zero.
            let record = match bus.and_then(|bus| bus.facts().ok()) {
                Some(facts) => json!(facts),
                None => Value::Null,
            };
            Ok(json!({
                "state": state,
                "health": health,
                "events": events,
                "updateEvents": update_events,
                "forwardEvents": forward_events,
                "record": record,
                // A recorded digest is not a measurement. This is the file the supervisor will boot
                // next, hashed now, so a baseline whose sidecar and bytes disagree cannot hide
                // behind its own metadata. The path is resolved from the version tree first: a
                // legacy `baseline/current` path left by an older writer names a binary that is no
                // longer booted, so hashing it would compare a fresh digest with a stale file.
                "baseline": baseline_facts(&baseline_with_real_exe(state.clone(), store)),
            })
            .to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the state capability does not declare this tool"
        ))),
    }
}

/// Point the baseline facts at the exe the launcher actually boots before hashing it.
///
/// A versioned install names its release in `<install>/current.txt`; the path an older document
/// recorded (`baseline/current/<exe>`) is a legacy generation that forward-only version swaps never
/// rotate. Resolving from the pointer keeps an old document honest without waiting for a restart.
/// A missing pointer keeps the recorded path (the pre-versioned layout), and an unusable pointer
/// resolves to a path that cannot name a file: a missing file is never reported as a match.
fn baseline_with_real_exe(state: Value, store: &Store) -> Value {
    let legacy = state
        .get("baseline")
        .and_then(|baseline| baseline.get("exe"))
        .and_then(Value::as_str)
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    let real = crate::store::baseline_exe_for(store.install_dir(), &legacy);
    let mut state = state;
    if let Some(exe) = state.get_mut("baseline").and_then(|b| b.get_mut("exe")) {
        *exe = Value::String(real.display().to_string());
    }
    state
}

/// The baseline pair as the disk holds it: the path the state document names, the digest
/// it records, and the digest of the file actually there.
///
/// `matches` is false when either side is missing — an unreadable file is not a match, and a
/// document that names no baseline has nothing to compare (`null`).
fn baseline_facts(state: &Value) -> Value {
    let Some(baseline) = state.get("baseline") else {
        return Value::Null;
    };
    let Some(path) = baseline.get("exe").and_then(Value::as_str) else {
        return Value::Null;
    };
    let recorded = baseline.get("sha256").and_then(Value::as_str);
    let file = sha256_of_file(std::path::Path::new(path)).ok();
    let matches = match (&file, recorded) {
        (Some(file), Some(recorded)) => file.eq_ignore_ascii_case(recorded),
        _ => false,
    };
    json!({
        "path": path,
        "recorded": recorded,
        "file": file,
        "matches": matches,
    })
}

/// The sha256 of a file, read in chunks so a large binary is not held in memory.
fn sha256_of_file(path: &std::path::Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_facts_compare_the_file_not_only_the_record() {
        let dir = std::env::temp_dir().join(format!("state-baseline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("the test dir");
        let exe = dir.join("summrise-device.exe");
        std::fs::write(&exe, b"the installed bytes").expect("the fixture writes");
        let digest = sha256_of_file(&exe).expect("the fixture hashes");

        let state = json!({
            "baseline": { "exe": exe, "sha256": digest.clone() }
        });
        let facts = baseline_facts(&state);
        assert_eq!(facts["matches"], true, "{facts}");
        assert_eq!(facts["file"], digest);

        std::fs::write(&exe, b"a different build").expect("the file changes");
        let facts = baseline_facts(&state);
        assert_eq!(facts["matches"], false, "{facts}");
        assert_ne!(facts["file"], digest);

        assert_eq!(
            baseline_facts(&json!({})),
            Value::Null,
            "no baseline has nothing to compare"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The health check must hash the binary the supervisor actually boots. A versioned install
    /// leaves a stale 2.0.19 exe at `baseline/current`, so hashing `state.baseline.exe` while the
    /// digest was refreshed to 2.0.42 produces a false `matches=false`.
    #[test]
    fn state_get_hashes_the_real_current_version_exe_not_the_stale_legacy_baseline() {
        use crate::config::Release;
        use crate::store::Store;
        use crate::test_support::TempDir;

        let dir = TempDir::new("state-version-tree");
        let install = dir.join("install");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data dir is creatable");

        // The binary the supervisor boots: versions/2.0.42/<exe>, named by current.txt.
        let version_dir = install.join("versions").join("2.0.42");
        std::fs::create_dir_all(&version_dir).expect("the version dir is creatable");
        let real_exe = version_dir.join("summrise-device.exe");
        std::fs::write(&real_exe, b"the 2.0.42 bytes").expect("the real exe is writable");
        let digest = sha256_of_file(&real_exe).expect("the real exe hashes");

        // The stale 2.0.19 legacy baseline/current file, and the pointer that makes it irrelevant.
        let legacy = install
            .join("baseline")
            .join("current")
            .join("summrise-device.exe");
        std::fs::create_dir_all(legacy.parent().unwrap()).expect("the legacy dir is creatable");
        std::fs::write(&legacy, b"the 2.0.19 bytes").expect("the stale exe is writable");
        std::fs::write(install.join("current.txt"), b"versions/2.0.42\r\n")
            .expect("the pointer is writable");
        assert_ne!(
            sha256_of_file(&legacy).expect("the stale exe hashes"),
            digest,
            "the stale file must not be the one that matches"
        );

        // A document written by the old code: stale path, fresh digest for 2.0.42.
        let store = Store::new(
            &install,
            &data,
            Release {
                version: "2.0.42".to_owned(),
                sha256: digest.clone(),
                channel: "canary".to_owned(),
            },
        );
        let mut recorded = store.initial();
        recorded.baseline.exe = legacy.display().to_string();
        std::fs::write(store.state_path(), serde_json::to_vec(&recorded).unwrap())
            .expect("the state document is writable");

        let answer = match call("state.get", Map::new(), &store, "2.0.42", None) {
            Ok(answer) => answer,
            Err(_) => panic!("state.get must answer the state capability"),
        };
        let answer: Value = serde_json::from_str(&answer).expect("the answer is JSON");
        assert_eq!(
            answer["baseline"]["path"],
            real_exe.display().to_string(),
            "the reported path is the file actually hashed: {answer}"
        );
        assert_eq!(answer["baseline"]["matches"], true, "{answer}");
        assert_eq!(answer["baseline"]["file"], digest, "{answer}");
    }
}
