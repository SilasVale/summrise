//! B1: one process-wide append lock for the device's `events.jsonl`.
//!
//! Four writers share this file (`forward`, `store`'s update audit, `mcp`, `monitor`/`runs`). B1
//! routes the forward and update writers through ONE mutex so two lines cannot interleave into a
//! torn pair; migrating the remaining writers is B2 hardening. The same primitive is synchronous,
//! so the composed pre-exit hook can flush a `stopped` line before `process::exit(0)` rather than
//! leaving it in a detached `spawn_blocking` task.

use std::io::{self, Write};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

static APPEND_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn guard() -> std::sync::MutexGuard<'static, ()> {
    APPEND_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Append one already-serialised JSON line, holding the process-wide lock across the whole
/// rotate-open-write sequence. `max_bytes` is the audit's one-generation cap: when the append would
/// cross it, the current file is renamed to `events.1.jsonl` first, exactly like the audit's own
/// writer. `None` leaves rotation to the audit, which owns the cap for the other writers.
///
/// The whole line is written in ONE `write_all` while the lock is held, so another writer in this
/// process cannot land half of its line between this writer's bytes.
pub(crate) fn append_line(path: &Path, line: &str, max_bytes: Option<u64>) -> io::Result<()> {
    let _guard = guard();
    prepare_for_rotation(path, max_bytes.map(|cap| (cap, line.len() as u64)));
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let result = file.write_all(line.as_bytes());
    let _ = file.sync_all();
    result
}

/// Rotate before the append when `limit` says the line would cross the cap. One generation, by
/// rename, the same trade the audit makes: a growing log is a worse warning than a missing line.
fn prepare_for_rotation(path: &Path, limit: Option<(u64, u64)>) {
    let Some((cap, line_len)) = limit else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let needs_rotation = std::fs::metadata(path)
        .map(|meta| meta.len().saturating_add(line_len) > cap)
        .unwrap_or(false);
    if needs_rotation {
        let rotated = path.with_extension("1.jsonl");
        let _ = std::fs::remove_file(&rotated);
        let _ = std::fs::rename(path, &rotated);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two writers each emit a line in one `append_line`. Eight threads doing forty lines each
    /// must leave exactly 320 whole JSON lines: a torn pair is the defect B1 closes.
    #[test]
    fn concurrent_writers_never_interleave_a_line() {
        let dir = std::env::temp_dir().join(format!("summrise-event-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the fixture directory");
        let path = dir.join("events.jsonl");
        let threads: Vec<_> = (0..8u32)
            .map(|index| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for step in 0..40u32 {
                        let line =
                            format!("{{\"writer\":{index},\"step\":{step},\"tail\":\"done\"}}\n");
                        append_line(&path, &line, None).expect("the append");
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().expect("the writer did not panic");
        }
        let text = std::fs::read_to_string(&path).expect("the log is readable");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 8 * 40, "one line per append");
        for line in lines {
            let parsed: serde_json::Value = serde_json::from_str(line)
                .unwrap_or_else(|error| panic!("a torn line reached the audit: {line}: {error}"));
            assert_eq!(parsed["tail"], "done");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A synchronous append is readable the moment the writer returns — no join, no sleep. That is
    /// the ordering the composed exit hook relies on before `process::exit(0)`.
    #[test]
    fn a_synchronous_append_is_readable_before_the_writer_returns() {
        let dir = std::env::temp_dir().join(format!("summrise-event-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the fixture directory");
        let path = dir.join("events.jsonl");
        let line = "{\"event\":\"forward.stopped\",\"rule\":\"r\"}\n";
        append_line(&path, line, None).expect("the append");
        let text = std::fs::read_to_string(&path).expect("the line is already there");
        let parsed: serde_json::Value = serde_json::from_str(text.trim()).expect("parseable JSON");
        assert_eq!(parsed["event"], "forward.stopped");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Rotation keeps exactly one generation and the new line lands in the fresh file.
    #[test]
    fn rotation_keeps_one_generation_under_the_cap() {
        let dir =
            std::env::temp_dir().join(format!("summrise-event-rotate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the fixture directory");
        let path = dir.join("events.jsonl");
        let first = "{\"n\":1}\n";
        append_line(&path, first, Some(15)).expect("the first append");
        let second = "{\"n\":2}\n";
        append_line(&path, second, Some(15)).expect("the rotating append");
        assert_eq!(
            std::fs::read_to_string(&path).expect("the fresh file"),
            second
        );
        assert!(
            path.with_extension("1.jsonl").exists(),
            "one generation is kept"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
