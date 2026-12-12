//! The paging model of the activity transcript: the bounded page sizes, the window counts and
//! the cursor spelling.
//!
//! Everything here is a pure function of the rows the row model produced; there is no I/O. The
//! parent module re-exports these items at `crate::activity`, so their paths are unchanged.

use super::rows::{ActivityPage, ActivityRow, GroupCounts};

/// The largest new-begin page size (or newest-window size without a cursor). The audit window is
/// 200 lines, so one answer still carries at most that many rows; a query cannot ask for an
/// unbounded document.
pub(crate) const MAX_ROWS: usize = 200;

/// The page size a request without a `limit` gets. The first paint asks for [`MAX_ROWS`] because it
/// draws the whole bounded tail; the route's default is the smaller amount a poll actually needs.
pub(crate) const DEFAULT_LIMIT: usize = 50;

/// The counts over a set of rows, per group and in total.
pub(crate) fn group_counts(rows: &[ActivityRow]) -> GroupCounts {
    let mut counts = GroupCounts::default();
    for row in rows {
        counts.add(row);
    }
    counts
}

/// One answer of [`page_of`]: the rows of a window, the cursor to ask after them, and the counts
/// of the whole window.
///
/// Without `after`, the answer is the newest `limit` rows, oldest first, and `more` says older rows
/// exist: the initial read of a client that did not start from the page's first paint.
///
/// With `after` (the greatest begin-`seq` the caller has), the answer is two sets, oldest first:
/// the first `limit` rows whose `begin` comes after it, and **every** row at or before it whose
/// `end` comes after it. `limit` is the new-begin page size, not a total-rows cap: a late `end` is
/// always included, so a running call's outcome cannot be skipped by new begins that arrived
/// before the next poll. The second set is bounded by the audit window, not by `limit`; a page
/// re-reads rows by `id`, so a row in both sets is one row to the reader. `next` is the greatest
/// begin-`seq` in the new-begin set, or the caller's `after` when that set was empty. `more` is true
/// when new begins were cut. `boot` and `truncated` travel with the answer for the page's render and
/// are not part of the JSON the route returns.
pub(crate) fn page_of(
    rows: &[ActivityRow],
    after: Option<u64>,
    limit: usize,
    _boot: u64,
    truncated: bool,
) -> ActivityPage {
    let limit = limit.clamp(1, MAX_ROWS);
    let counts = group_counts(rows);

    let (page, next, more) = match after {
        None => {
            let start = rows.len().saturating_sub(limit);
            let page = rows[start..].to_vec();
            let next = page.iter().map(|row| row.seq).max().unwrap_or(0);
            // "More" means the record continues in the older direction: either rows the page left
            // out of this window, or rows the 200-line tail cut off before this window started.
            (page, next, start > 0 || truncated)
        }
        Some(after) => {
            let new_begins: Vec<&ActivityRow> = rows.iter().filter(|row| row.seq > after).collect();
            let more = new_begins.len() > limit;
            let mut page: Vec<ActivityRow> = new_begins
                .iter()
                .take(limit)
                .map(|row| (*row).clone())
                .collect();
            // Every late end, outside the new-begin page size: dropping one would leave the row
            // "running" forever once newer begins moved the cursor past its end.
            page.extend(
                rows.iter()
                    .filter(|row| row.seq <= after && row.end_seq.is_some_and(|end| end > after))
                    .cloned(),
            );
            page.sort_by_key(|row| row.seq);
            let next = page
                .iter()
                .filter(|row| row.seq > after)
                .map(|row| row.seq)
                .max()
                .unwrap_or(after);
            (page, next, more)
        }
    };

    ActivityPage {
        rows: page,
        next,
        more,
        counts,
        #[cfg(test)]
        boot: _boot,
        #[cfg(test)]
        truncated,
    }
}

/// The cursor spelling: this boot's id, a dot, then the row's `seq`.
#[cfg(test)]
pub(crate) fn cursor_string(boot: u64, seq: u64) -> String {
    format!("{boot}.{seq}")
}

/// The `(boot, seq)` a cursor spells, or `None` when it does not spell one.
pub(crate) fn parse_cursor(text: &str) -> Option<(u64, u64)> {
    let (boot, seq) = text.split_once('.')?;
    Some((boot.parse().ok()?, seq.parse().ok()?))
}
