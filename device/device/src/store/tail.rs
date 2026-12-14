//! The bounded readers over `events.jsonl`: the generic tail, the explicit full-read opt-ins and
//! the prefix-filtered variants. Every reader streams the log once and retains only what it
//! returns.

use std::collections::VecDeque;
use std::io::BufRead;
use std::io::BufReader;

use super::{Store, StoreError};

/// How many trailing `events.jsonl` lines the local panel and `state.get` both show.
///
/// One number for both surfaces: the console's events page and the device's own `/api/panel` must
/// show the same tail, and a divergence here would be invisible from either side alone.
pub const EVENT_TAIL: usize = 10;

/// The hard ceiling on rows any bounded `events.jsonl` tail reader returns (L3039).
///
/// `EVENT_TAIL` is what the panel and `state.get` ask for; this ceiling is what a caller gets
/// when it asks for more — including `usize::MAX`, which previously materialised the whole log
/// before trimming. A reader that genuinely needs every row must say so through the explicit
/// `tail_events_all` / `tail_events_with_prefix_all` opt-ins instead of smuggling an unbounded
/// read through a limit. 1,000 rows is far above every current surface (10) and small enough
/// that the retained tail stays a bounded, panel-sized answer no matter how large the log grows.
pub const MAX_TAIL_EVENTS: usize = 1_000;

impl Store {
    /// The last `limit` lines of `events.jsonl`, oldest first, each as JSON when it parses as JSON.
    ///
    /// Missing file is an empty list, not an error: a device that has never repaired anything has no
    /// events, and the panel says "none" rather than showing a failure.
    ///
    /// `limit` is clamped to [`MAX_TAIL_EVENTS`]: asking for `usize::MAX` returns the last
    /// `MAX_TAIL_EVENTS` rows, never the whole log. The log is streamed line by line and only the
    /// retained tail is held in memory, so the answer's size no longer grows with the file. For
    /// `limit <= MAX_TAIL_EVENTS` the result is exactly what the previous whole-file reader
    /// returned; a caller that truly needs every row must use [`Self::tail_events_all`].
    pub fn tail_events(&self, limit: usize) -> Result<Vec<serde_json::Value>, StoreError> {
        self.read_event_tail(None, Some(limit.min(MAX_TAIL_EVENTS)))
    }

    /// Every row of `events.jsonl`, oldest first — the explicit full-read opt-in (L3039).
    ///
    /// This is the only unbounded reader, and it is named so a grep for it finds the cost: the
    /// result grows with the log. Bounded callers (the panel, `state.get`) must use
    /// [`Self::tail_events`] instead. A missing log is an empty list, as everywhere here.
    #[allow(dead_code)] // explicit opt-in API: no production caller today, exercised by tests
    pub fn tail_events_all(&self) -> Result<Vec<serde_json::Value>, StoreError> {
        self.read_event_tail(None, None)
    }

    /// Stream `events.jsonl` once, keeping only the last `retain` rows (or every row when
    /// `retain` is `None`), optionally restricted to rows whose JSON `event` starts with
    /// `prefix`. Blank lines are skipped and a non-JSON line keeps the text fallback, exactly as
    /// the whole-file reader did; a missing log is an empty list.
    fn read_event_tail(
        &self,
        prefix: Option<&str>,
        retain: Option<usize>,
    ) -> Result<Vec<serde_json::Value>, StoreError> {
        let file = match std::fs::File::open(self.data.join("events.jsonl")) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(StoreError::Io(error)),
        };
        let mut tail: VecDeque<serde_json::Value> = VecDeque::new();
        for line in BufReader::new(file).lines() {
            let line = line.map_err(StoreError::Io)?;
            if line.trim().is_empty() {
                continue;
            }
            let value: serde_json::Value =
                serde_json::from_str(&line).unwrap_or(serde_json::Value::String(line));
            if let Some(prefix) = prefix {
                let matched = value
                    .get("event")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|event| event.starts_with(prefix));
                if !matched {
                    continue;
                }
            }
            match retain {
                Some(0) => {}
                Some(limit) => {
                    tail.push_back(value);
                    while tail.len() > limit {
                        tail.pop_front();
                    }
                }
                None => tail.push_back(value),
            }
        }
        Ok(tail.into_iter().collect())
    }

    /// The last `limit` structured update events whose `event` starts with `prefix`.
    ///
    /// An additive reader: it filters the same JSON lines `tail_events` reads, so a legacy
    /// row stays untouched and a torn line keeps the generic reader's text fallback. A missing log
    /// is an empty answer, not a failure.
    pub fn tail_update_events(
        &self,
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<serde_json::Value>, StoreError> {
        self.tail_events_with_prefix(prefix, limit)
    }

    /// The generalised reader behind the update wrapper and the B1 forward-events surface. The
    /// prefix is matched on the JSON `event` key; a legacy non-JSON line keeps the generic reader's
    /// text fallback and cannot match a closed-set prefix.
    ///
    /// `limit` is clamped to [`MAX_TAIL_EVENTS`] and applies AFTER the prefix filter, as before:
    /// the answer is the last `limit` matching rows however far back they sit, but the scan
    /// retains only those rows instead of materialising the whole log through
    /// `tail_events(usize::MAX)` (L3039). A caller that truly needs every matching row must use
    /// [`Self::tail_events_with_prefix_all`].
    pub fn tail_events_with_prefix(
        &self,
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<serde_json::Value>, StoreError> {
        self.read_event_tail(Some(prefix), Some(limit.min(MAX_TAIL_EVENTS)))
    }

    /// Every row whose JSON `event` starts with `prefix`, oldest first — the explicit full-read
    /// opt-in (L3039). Bounded callers must use [`Self::tail_events_with_prefix`] instead.
    #[allow(dead_code)] // explicit opt-in API: no production caller today, exercised by tests
    pub fn tail_events_with_prefix_all(
        &self,
        prefix: &str,
    ) -> Result<Vec<serde_json::Value>, StoreError> {
        self.read_event_tail(Some(prefix), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::config::Release;

    /// B1: the generalised prefix reader bounds AFTER filtering and serves the forward tail with
    /// the same oldest-first shape as the update tail. Legacy lines stay untouched.
    #[test]
    fn tail_events_with_prefix_filters_and_bounds() {
        let dir =
            std::env::temp_dir().join(format!("summrise-store-prefix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = Store::new(&dir, &dir, Release::standalone());
        let mut text = String::new();
        for n in 0..5 {
            text.push_str(&format!("{{\"event\":\"forward.healthy\",\"n\":{n}}}\n"));
        }
        text.push_str("{\"event\":\"update.applied\",\"n\":9}\n");
        text.push_str("a legacy line that is not JSON at all\n");
        std::fs::write(dir.join("events.jsonl"), text).expect("the fixture log");

        let forward = store
            .tail_events_with_prefix("forward.", 3)
            .expect("the reader");
        assert_eq!(
            forward.len(),
            3,
            "the limit applies AFTER the prefix filter"
        );
        assert_eq!(forward[0]["n"], 2, "oldest first within the bounded tail");
        assert_eq!(forward[2]["n"], 4);
        let update = store
            .tail_events_with_prefix("update.", 10)
            .expect("the reader");
        assert_eq!(update.len(), 1);
        let all = store.tail_events(usize::MAX).expect("the generic reader");
        assert_eq!(
            all.len(),
            7,
            "legacy lines are still readable and unmodified"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// L3039: the bounded readers clamp any limit (including `usize::MAX`) to `MAX_TAIL_EVENTS`
    /// and keep only that tail, while the full log is reachable solely through the explicit
    /// `*_all` opt-ins. A zero limit and a missing log stay empty, as before.
    #[test]
    fn tail_events_limit_is_clamped_and_all_is_explicit_opt_in() {
        let dir = std::env::temp_dir().join(format!("summrise-store-clamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = Store::new(&dir, &dir, Release::standalone());

        assert!(store.tail_events(10).expect("missing log").is_empty());
        assert!(store.tail_events_all().expect("missing log").is_empty());

        let total = MAX_TAIL_EVENTS + 5;
        let mut text = String::new();
        for n in 0..total {
            text.push_str(&format!("{{\"event\":\"forward.healthy\",\"n\":{n}}}\n"));
        }
        std::fs::write(dir.join("events.jsonl"), text).expect("the fixture log");

        let clamped = store.tail_events(usize::MAX).expect("the clamped reader");
        assert_eq!(clamped.len(), MAX_TAIL_EVENTS, "usize::MAX is clamped");
        assert_eq!(clamped[0]["n"], 5, "oldest first within the retained tail");
        assert_eq!(clamped[MAX_TAIL_EVENTS - 1]["n"], total - 1);
        assert_eq!(
            store
                .tail_events(MAX_TAIL_EVENTS + 500)
                .expect("an over-limit reader")
                .len(),
            MAX_TAIL_EVENTS
        );
        assert!(
            store.tail_events(0).expect("a zero limit").is_empty(),
            "a zero limit stays empty"
        );

        let all = store.tail_events_all().expect("the explicit opt-in");
        assert_eq!(all.len(), total, "the opt-in still returns every row");
        assert_eq!(all[0]["n"], 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// L3039: the prefix reader bounds AFTER filtering (sparse matches far back in the log are
    /// still found) yet never retains more than the clamped limit, and its `*_all` opt-in
    /// returns every match. This is the regression guard for replacing the internal
    /// `tail_events(usize::MAX)` whole-log materialisation with a streaming scan.
    #[test]
    fn tail_events_with_prefix_bounds_after_filter_without_materialising_all() {
        let dir = std::env::temp_dir().join(format!(
            "summrise-store-prefix-bound-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = Store::new(&dir, &dir, Release::standalone());

        // Sparse matches: three forward rows separated by twenty update rows each.
        let mut text = String::new();
        for n in 0..3 {
            text.push_str(&format!("{{\"event\":\"forward.healthy\",\"n\":{n}}}\n"));
            for m in 0..20 {
                text.push_str(&format!("{{\"event\":\"update.applied\",\"m\":{m}}}\n"));
            }
        }
        std::fs::write(dir.join("events.jsonl"), &text).expect("the fixture log");
        let sparse = store
            .tail_events_with_prefix("forward.", 2)
            .expect("the sparse reader");
        assert_eq!(sparse.len(), 2, "the limit applies after the filter");
        assert_eq!(sparse[0]["n"], 1);
        assert_eq!(sparse[1]["n"], 2);
        assert_eq!(
            store
                .tail_events_with_prefix("forward.", usize::MAX)
                .expect("the clamped prefix reader")
                .len(),
            3
        );
        assert_eq!(
            store
                .tail_events_with_prefix_all("forward.")
                .expect("the explicit opt-in")
                .len(),
            3
        );

        // Over-limit matches interleaved with other rows: the bounded reader clamps, the
        // opt-in does not.
        let mut text = String::new();
        for n in 0..(MAX_TAIL_EVENTS + 3) {
            text.push_str(&format!("{{\"event\":\"forward.healthy\",\"n\":{n}}}\n"));
            text.push_str("{\"event\":\"update.applied\",\"n\":0}\n");
        }
        std::fs::write(dir.join("events.jsonl"), text).expect("the second fixture log");
        let clamped = store
            .tail_events_with_prefix("forward.", usize::MAX)
            .expect("the clamped prefix reader");
        assert_eq!(
            clamped.len(),
            MAX_TAIL_EVENTS,
            "the prefix limit is clamped"
        );
        assert_eq!(clamped[0]["n"], 3, "oldest first within the retained tail");
        assert_eq!(
            store
                .tail_events_with_prefix_all("forward.")
                .expect("the explicit opt-in")
                .len(),
            MAX_TAIL_EVENTS + 3
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
