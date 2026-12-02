//! Boot-scoped, bounded in-memory store of pre-write file baselines.
//!
//! A baseline is the bounded bytes of a file captured *before* an AI write, keyed by the work
//! session that made the write and the normalized path. It lives only for this device process's
//! boot: a fresh `Baselines` models a fresh boot and knows nothing about earlier writes. Nothing
//! here reads a file, logs, or puts a path or captured byte into any `Debug`/error text.

// Stage 4 Task 1 lands this store before its callers: Task 2 wires `capture` into `files.write`,
// Task 3 adds the pure diff engine over `Baseline`, and Task 4 consumes `get`/`diff_text` from the
// endpoint. Until those callers land, only the tests construct these items, so the whole module is
// still dead code in a production build and this allowance remains necessary.
#![allow(dead_code)]

use std::sync::Mutex;

/// The most bytes any single baseline retains. A capture over this window is cut and flagged
/// `truncated`; the caller never reads more than this from the file in the first place.
pub(crate) const BASELINE_MAX_BYTES: usize = 64 * 1024;

/// The most distinct `(session, path)` baselines retained per boot. Beyond this the oldest
/// insertion is evicted, so memory stays bounded and no disk spill exists.
pub(crate) const BASELINE_MAX_PATHS: usize = 32;

/// The bounded pre-write bytes for one `(session, path)`, plus the honest capture flags.
///
/// No `Debug` derive: a derived formatter would print the captured bytes, and letting this value
/// reach an error sentence would leak file content. Clone is allowed so the read side can hand
/// out a snapshot without exposing the stored value.
#[derive(Clone)]
pub(crate) struct Baseline {
    pub bytes: Vec<u8>,
    pub existed: bool,
    pub truncated: bool,
}

/// A boot-scoped, bounded baseline store. There is deliberately no global or `OnceLock` instance:
/// constructing a new `Baselines` is how a new boot is modelled, and dropping it forgets every
/// baseline. The store is shared by `Arc` where more than one component needs it.
///
/// The entries vector is an insertion-ordered map of at most [`BASELINE_MAX_PATHS`] pairs. A small
/// `Vec` keeps FIFO eviction deterministic without a new dependency; lookups are linear over at
/// most 32 entries.
pub(crate) struct Baselines {
    entries: Mutex<Vec<((String, String), Baseline)>>,
}

impl Baselines {
    /// Create an empty store for one boot.
    pub(crate) fn new() -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
        }
    }

    /// Store the pre-write bytes for `(session, path)`, cutting at [`BASELINE_MAX_BYTES`] and
    /// setting `truncated` when bytes were cut or the caller already truncated its read window.
    ///
    /// This function never touches the filesystem and emits no log: it only records bytes the
    /// caller already has. Re-capturing an existing key updates its value in place (its FIFO
    /// position is unchanged); a new key is appended, and the oldest insertion is evicted while
    /// the cap is exceeded.
    pub(crate) fn capture(
        &self,
        session: &str,
        path: &str,
        bytes: &[u8],
        existed: bool,
        truncated: bool,
    ) {
        let cut = bytes.len() > BASELINE_MAX_BYTES;
        let kept = if cut {
            &bytes[..BASELINE_MAX_BYTES]
        } else {
            bytes
        };
        let baseline = Baseline {
            bytes: kept.to_vec(),
            existed,
            truncated: truncated || cut,
        };
        let key = (session.to_owned(), path.to_owned());

        // A poisoned lock cannot hide corrupt shared state here: the critical section only
        // mutates this vector, so recovering the inner guard is safe.
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = entries.iter().position(|(k, _)| k == &key) {
            entries[pos].1 = baseline;
        } else {
            entries.push((key, baseline));
        }
        while entries.len() > BASELINE_MAX_PATHS {
            entries.remove(0);
        }
    }

    /// Return a snapshot of the baseline for `(session, path)`, or `None` when this boot has no
    /// entry. The session is part of the key, so a lookup can never cross into another session.
    pub(crate) fn get(&self, session: &str, path: &str) -> Option<Baseline> {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries
            .iter()
            .find(|(k, _)| k.0.as_str() == session && k.1.as_str() == path)
            .map(|(_, baseline)| baseline.clone())
    }
}

/// One rendered line of a text diff. `text` is UTF-8 and never holds a raw byte dump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

/// Whether a rendered line is unchanged, new, or gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiffLineKind {
    Context,
    Added,
    Removed,
}

/// A bounded, ordered description of what changed between a baseline and the current bytes.
/// `truncated` is the honest flag that either the baseline capture or the line budget cut the view;
/// `new_file` means there was no baseline at all rather than an empty "no changes" success.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Diff {
    pub lines: Vec<DiffLine>,
    pub truncated: bool,
    pub new_file: bool,
}

/// A typed refusal. This is a unit variant on purpose: no file content, path or raw byte can be
/// carried into an error sentence from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiffError {
    NotText,
}

/// Upper bound on the LCS DP table, in cells. A middle region larger than this is reported as one
/// honest whole-block replacement instead of an unbounded allocation. With `u32` cells this caps
/// the temporary table at 256 KiB, independent of how large the two inputs are.
const LCS_MAX_CELLS: usize = 256 * 256;

/// Append one line while the `max_lines` budget lasts. Once a line is dropped, every later line is
/// dropped too, so the engine stops allocating strings as soon as the cap is hit.
fn push_diff_line(
    out: &mut Vec<DiffLine>,
    max_lines: usize,
    kind: DiffLineKind,
    text: &str,
    dropped: &mut bool,
) {
    if *dropped || out.len() >= max_lines {
        *dropped = true;
        return;
    }
    out.push(DiffLine {
        kind,
        text: text.to_owned(),
    });
}

/// Render the region that differs, after equal prefixes and suffixes have been trimmed away.
fn emit_changed_middle(
    old: &[&str],
    new: &[&str],
    max_lines: usize,
    out: &mut Vec<DiffLine>,
    dropped: &mut bool,
) {
    if old.is_empty() {
        for text in new {
            push_diff_line(out, max_lines, DiffLineKind::Added, text, dropped);
        }
        return;
    }
    if new.is_empty() {
        for text in old {
            push_diff_line(out, max_lines, DiffLineKind::Removed, text, dropped);
        }
        return;
    }

    if old.len().saturating_mul(new.len()) > LCS_MAX_CELLS {
        // Too large for the bounded table: say "all of this was replaced" rather than guess a
        // smaller edit. This is still an honest, ordered diff.
        for text in old {
            push_diff_line(out, max_lines, DiffLineKind::Removed, text, dropped);
        }
        for text in new {
            push_diff_line(out, max_lines, DiffLineKind::Added, text, dropped);
        }
        return;
    }

    // Suffix LCS: dp[i][j] is the common subsequence length of old[i..] and new[j..]. Walking it
    // forward emits lines in file order, with a replacement shown as Removed then Added.
    let (n, m) = (old.len(), new.len());
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if old[i] == new[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if old[i] == new[j] {
            push_diff_line(out, max_lines, DiffLineKind::Context, old[i], dropped);
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            push_diff_line(out, max_lines, DiffLineKind::Removed, old[i], dropped);
            i += 1;
        } else {
            push_diff_line(out, max_lines, DiffLineKind::Added, new[j], dropped);
            j += 1;
        }
    }
    while i < n {
        push_diff_line(out, max_lines, DiffLineKind::Removed, old[i], dropped);
        i += 1;
    }
    while j < m {
        push_diff_line(out, max_lines, DiffLineKind::Added, new[j], dropped);
        j += 1;
    }
}

/// Compare a captured UTF-8 baseline with the current UTF-8 bytes and return a bounded line diff.
///
/// This is a pure function: no filesystem, no session, no policy. The caller decides `max_lines`
/// and caps the bytes it passes in; the engine only refuses invalid UTF-8 with a data-free
/// [`DiffError::NotText`]. Equal prefixes and suffixes are trimmed first, so an unchanged file or a
/// small local edit costs linear time; only the differing middle may use the bounded LCS table.
pub(crate) fn diff_text(
    before: Option<&Baseline>,
    after: &[u8],
    max_lines: usize,
) -> Result<Diff, DiffError> {
    let before_text = match before {
        Some(baseline) => std::str::from_utf8(&baseline.bytes).map_err(|_| DiffError::NotText)?,
        None => "",
    };
    let after_text = std::str::from_utf8(after).map_err(|_| DiffError::NotText)?;

    let old: Vec<&str> = before_text.lines().collect();
    let new: Vec<&str> = after_text.lines().collect();
    let input_truncated = before.is_some_and(|baseline| baseline.truncated);
    let new_file = before.is_none();

    let mut lines = Vec::new();
    let mut dropped = false;

    // Common prefix: linear in the usual case where little changed.
    let mut start = 0usize;
    while start < old.len() && start < new.len() && old[start] == new[start] {
        push_diff_line(
            &mut lines,
            max_lines,
            DiffLineKind::Context,
            old[start],
            &mut dropped,
        );
        start += 1;
    }

    // Common suffix: find it backwards, emit it forwards after the changed middle.
    let mut old_end = old.len();
    let mut new_end = new.len();
    while old_end > start && new_end > start && old[old_end - 1] == new[new_end - 1] {
        old_end -= 1;
        new_end -= 1;
    }
    let suffix_start = old_end;

    emit_changed_middle(
        &old[start..old_end],
        &new[start..new_end],
        max_lines,
        &mut lines,
        &mut dropped,
    );

    while old_end < old.len() {
        push_diff_line(
            &mut lines,
            max_lines,
            DiffLineKind::Context,
            old[old_end],
            &mut dropped,
        );
        old_end += 1;
    }
    debug_assert_eq!(old.len() - suffix_start, new.len() - new_end);

    Ok(Diff {
        lines,
        truncated: input_truncated || dropped,
        new_file,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capture_is_keyed_by_session_and_path() {
        let store = Baselines::new();
        store.capture("w-a", "note.txt", b"old", true, false);
        store.capture("w-b", "note.txt", b"other", false, true);

        let a = store.get("w-a", "note.txt").expect("w-a baseline");
        assert_eq!(a.bytes, b"old");
        assert!(a.existed);
        assert!(!a.truncated);

        let b = store.get("w-b", "note.txt").expect("w-b baseline");
        assert_eq!(b.bytes, b"other");
        assert!(!b.existed);
        assert!(b.truncated);
    }

    #[test]
    fn the_oldest_baseline_is_evicted_at_the_cap() {
        let store = Baselines::new();
        // 33 paths against a 32-path cap: the first must be evicted, 2..=33 retained.
        for i in 1..=33 {
            store.capture("w", &format!("path-{i:02}.txt"), b"x", true, false);
        }

        assert!(store.get("w", "path-01.txt").is_none());
        for i in 2..=33 {
            let path = format!("path-{i:02}.txt");
            assert!(store.get("w", &path).is_some(), "{path} should remain");
        }
    }

    #[test]
    fn a_fresh_store_has_no_baseline() {
        let first = Baselines::new();
        first.capture("w", "note.txt", b"old", true, false);

        let second = Baselines::new();
        assert!(second.get("w", "note.txt").is_none());
    }

    // The diff suite lives under a `diff_text`-named module so a focused
    // `cargo test ... diff_text` selects exactly these five cases.
    mod diff_text_tests {
        use super::*;

        fn baseline(text: &str) -> Baseline {
            Baseline {
                bytes: text.as_bytes().to_vec(),
                existed: true,
                truncated: false,
            }
        }

        /// A typed `NotText` refusal must carry neither the fixture's marker, its prefix, nor
        /// any of its raw bytes (including the invalid UTF-8 bytes) in any rendered form.
        fn assert_not_text_without_leaking(err: &DiffError, marker: &[u8], prefix: &[u8]) {
            assert!(
                matches!(err, DiffError::NotText),
                "non-UTF-8 input must be a typed NotText refusal"
            );
            let rendered = format!("{err:?}");
            assert_eq!(
                rendered, "NotText",
                "a NotText error must carry no bytes and no path"
            );
            for byte in marker
                .iter()
                .chain(prefix.iter())
                .chain([0xff_u8, 0xfe, 0x80].iter())
            {
                assert!(
                    !rendered.contains(&format!("{byte}")),
                    "fixture byte {byte} leaked into the error text"
                );
            }
        }

        #[test]
        fn a_small_change_shows_only_added_and_removed_lines() {
            let before = baseline("alpha\nbeta\ngamma");
            let diff = diff_text(Some(&before), b"alpha\nBETA\ngamma", 200).expect("text diff");

            assert!(!diff.truncated);
            assert!(!diff.new_file);
            assert_eq!(diff.lines.len(), 4);
            assert!(matches!(diff.lines[0].kind, DiffLineKind::Context));
            assert_eq!(diff.lines[0].text, "alpha");
            assert!(matches!(diff.lines[1].kind, DiffLineKind::Removed));
            assert_eq!(diff.lines[1].text, "beta");
            assert!(matches!(diff.lines[2].kind, DiffLineKind::Added));
            assert_eq!(diff.lines[2].text, "BETA");
            assert!(matches!(diff.lines[3].kind, DiffLineKind::Context));
            assert_eq!(diff.lines[3].text, "gamma");
        }

        #[test]
        fn an_identical_pair_has_no_changed_lines() {
            let before = baseline("same\ntext\nagain");
            let diff = diff_text(Some(&before), b"same\ntext\nagain", 200).expect("text diff");

            assert!(!diff.truncated);
            assert!(!diff.new_file);
            assert_eq!(diff.lines.len(), 3);
            assert!(
                diff.lines
                    .iter()
                    .all(|line| matches!(line.kind, DiffLineKind::Context)),
                "identical text must contain no added or removed lines"
            );
            assert_eq!(diff.lines[0].text, "same");
            assert_eq!(diff.lines[1].text, "text");
            assert_eq!(diff.lines[2].text, "again");
        }

        #[test]
        fn a_non_utf8_pair_is_refused_without_leaking_bytes() {
            let marker = b"LEAKMARKER";
            let bad_before: Vec<u8> = b"head/"
                .iter()
                .chain(marker.iter())
                .chain([0xff_u8, 0xfe].iter())
                .copied()
                .collect();
            let bad_after: Vec<u8> = b"tail/"
                .iter()
                .chain(marker.iter())
                .chain([0x80_u8].iter())
                .copied()
                .collect();
            let valid = baseline("plain text");

            // Refuse when the captured baseline is not UTF-8.
            let left = Baseline {
                bytes: bad_before,
                existed: true,
                truncated: false,
            };
            let err = diff_text(Some(&left), b"plain text", 200)
                .expect_err("invalid UTF-8 baseline must be refused");
            assert_not_text_without_leaking(&err, marker, b"head");

            // Refuse when the current bytes are not UTF-8, even with a valid baseline.
            let err = diff_text(Some(&valid), &bad_after, 200)
                .expect_err("invalid UTF-8 current bytes must be refused");
            assert_not_text_without_leaking(&err, marker, b"tail");
        }

        #[test]
        fn an_over_cap_diff_is_truncated_and_says_so() {
            let before = baseline("anchor");
            let added: Vec<String> = (0..205).map(|i| format!("added-{i:03}")).collect();
            let after = format!("anchor\n{}", added.join("\n"));

            let diff = diff_text(Some(&before), after.as_bytes(), 200).expect("text diff");

            assert!(diff.truncated, "max_lines cut the result");
            assert_eq!(diff.lines.len(), 200, "never render more than max_lines");
            assert!(matches!(diff.lines[0].kind, DiffLineKind::Context));
            assert_eq!(diff.lines[0].text, "anchor");
            assert!(
                diff.lines[1..]
                    .iter()
                    .all(|line| matches!(line.kind, DiffLineKind::Added)),
                "remaining capped lines are additions"
            );
        }

        #[test]
        fn a_first_write_is_a_new_file_with_all_lines_added() {
            let diff = diff_text(None, b"first\nsecond\nthird", 200).expect("text diff");

            assert!(diff.new_file);
            assert!(!diff.truncated);
            assert_eq!(diff.lines.len(), 3);
            assert!(
                diff.lines
                    .iter()
                    .all(|line| matches!(line.kind, DiffLineKind::Added)),
                "a new file has only added lines"
            );
            assert_eq!(diff.lines[0].text, "first");
            assert_eq!(diff.lines[1].text, "second");
            assert_eq!(diff.lines[2].text, "third");
        }
    }
}
