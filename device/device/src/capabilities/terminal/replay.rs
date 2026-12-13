//! One session's output replay: the bounded ring a reader drains into, the screen a client
//! renders from it, and the snapshot one read answers from.
//!
//! Every backend drains into the same ring, so a line that writes faster than its client reads
//! fills the ring rather than the transport. These types are this module's; the registry keeps
//! the sessions themselves.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use super::{lock, EndFacts, PtyError, ReadAnswer};

#[cfg(test)]
mod tests;

/// The bounded tail of one session's output.
///
/// `total` is the absolute stream length and never decreases; `bytes` holds the newest `cap` of it.
/// The difference between the two is the earliest cursor the ring can still serve.
pub(super) struct Ring {
    bytes: VecDeque<u8>,
    total: u64,
    cap: usize,
}

impl Ring {
    pub(super) fn new(cap: usize) -> Ring {
        Ring {
            bytes: VecDeque::with_capacity(cap.min(64 * 1024)),
            total: 0,
            cap,
        }
    }

    /// Append output, dropping the oldest bytes once the cap is reached.
    fn append(&mut self, chunk: &[u8]) {
        self.total = self.total.saturating_add(chunk.len() as u64);
        if self.cap == 0 {
            self.bytes.clear();
            return;
        }
        if chunk.len() >= self.cap {
            self.bytes.clear();
            self.bytes
                .extend(chunk[chunk.len() - self.cap..].iter().copied());
            return;
        }
        let overflow = (self.bytes.len() + chunk.len()).saturating_sub(self.cap);
        if overflow > 0 {
            self.bytes.drain(..overflow);
        }
        self.bytes.extend(chunk.iter().copied());
    }

    /// The absolute stream length: the cursor a client gets after reading everything.
    pub(super) fn total(&self) -> u64 {
        self.total
    }

    /// The oldest cursor the ring can still serve.
    pub(super) fn earliest(&self) -> u64 {
        self.total - self.bytes.len() as u64
    }

    /// Everything the ring still holds, oldest first, without moving any cursor.
    pub(super) fn snapshot(&self) -> Vec<u8> {
        self.bytes.iter().copied().collect()
    }

    /// Copy from `cursor`, at most `limit` bytes, oldest first; `None` copies to the end.
    ///
    /// The returned cursor advances by exactly the bytes copied, so a paged reader resumes where
    /// its page ended. The refusal rules come before the limit and do not depend on it: a cursor
    /// the ring dropped, or one past the end, is the same typed error either way.
    fn read_from(&self, cursor: u64, limit: Option<usize>) -> Result<(Vec<u8>, u64), PtyError> {
        let earliest = self.earliest();
        if cursor > self.total {
            return Err(PtyError::CursorAhead {
                cursor,
                total: self.total,
            });
        }
        if cursor < earliest {
            return Err(PtyError::CursorTooOld { cursor, earliest });
        }
        let skip = (cursor - earliest) as usize;
        let retained = self.bytes.len() - skip;
        let take = limit.map_or(retained, |limit| limit.min(retained));
        let data = self.bytes.iter().skip(skip).take(take).copied().collect();
        Ok((data, cursor + take as u64))
    }
}

/// Render a byte stream as the last `lines` lines of plain text.
///
/// A screen is not a transcript: the escape sequences a real terminal consumes are noise to a
/// reader, `\r` is a cursor movement whose effect is already reflected in the stream, and only the
/// tail is on screen. Control characters that a terminal would act on rather than show are dropped
/// with the escapes; tabs and newlines survive because they are layout a person sees.
pub(super) fn screen_text(bytes: &[u8], lines: usize) -> String {
    if lines == 0 {
        return String::new();
    }
    let text = strip_ansi(&String::from_utf8_lossy(bytes));
    let mut kept: Vec<&str> = text.split('\n').collect();
    // A stream that ends on a newline has an empty last element; a person does not count it.
    if kept.last().is_some_and(|line| line.is_empty()) {
        kept.pop();
    }
    let start = kept.len().saturating_sub(lines);
    kept[start..].join("\n")
}

/// Remove the ANSI escape sequences a terminal would consume.
///
/// Covers CSI (`ESC [ … final`), OSC (`ESC ] … BEL` or `ESC \\`) and the two-byte escapes; anything
/// that is not an escape is kept byte for byte after a lossy UTF-8 conversion.
fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.next() {
                Some('[') => {
                    // CSI: parameter and intermediate bytes, then one final byte in @..~.
                    for inner in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&inner) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    // OSC: ends on BEL or on ST (ESC backslash).
                    while let Some(inner) = chars.next() {
                        if inner == '\u{7}' {
                            break;
                        }
                        if inner == '\u{1b}' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some(_) => {}
                None => break,
            }
            continue;
        }
        if ch == '\r' {
            continue;
        }
        if ch.is_control() && ch != '\n' && ch != '\t' {
            continue;
        }
        out.push(ch);
    }
    out
}

/// The reader thread's half of a session: the ring plus the facts a client can observe.
pub(super) struct Output {
    pub(super) ring: Ring,
    /// Wakes a long-poll reader when output arrives or the reader reaches EOF.
    pub(super) notify: Arc<tokio::sync::Notify>,
    /// The child's output ended (a natural exit or a read error), not necessarily a close.
    pub(super) eof: bool,
    /// The session is being closed; the reader must stop.
    pub(super) closed: bool,
    /// The child's exit facts, once the reader reaped it. A serial or SSH session has no child, so
    /// it keeps the default (both `None`).
    pub(super) end: EndFacts,
}

impl Output {
    /// Append output and wake one long-poll reader. `notify_one` keeps a permit when no reader is
    /// waiting, so an append between the reader's check and its await is not lost.
    pub(super) fn push(&mut self, chunk: &[u8]) {
        self.ring.append(chunk);
        self.notify.notify_one();
    }

    /// Mark the end and wake a reader so it can return `alive: false` without waiting out its poll.
    pub(super) fn finish(&mut self) {
        self.eof = true;
        self.notify.notify_one();
    }
}

/// Snapshot one read answer from a session's output, and the notifier a long poll parks on.
///
/// Only this session's ring lock is taken here; the registry is not involved. That is what keeps a
/// flooded feed from stalling a call about another session. `closed` is not read for the same reason
/// [`PtyRegistry::read_with_limit`] cannot see it: a closing session is already out of the registry,
/// so the end a reader can read is the reader's EOF.
pub(super) fn read_output(
    output: &Mutex<Output>,
    cursor: u64,
    limit: Option<usize>,
) -> Result<(ReadAnswer, Arc<tokio::sync::Notify>), PtyError> {
    let output = lock(output);
    let (data, cursor) = output.ring.read_from(cursor, limit)?;
    Ok((
        ReadAnswer {
            data,
            cursor,
            alive: !output.eof,
            end: output.end.clone(),
        },
        Arc::clone(&output.notify),
    ))
}
