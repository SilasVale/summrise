//! The terminal capability's output buffer: the bounded ring, the screen rendering and the
//! reader's observable output.
//!
//! Split out of `capabilities::terminal` as a pure move; the parent imports the items its
//! registry and session code use.

use super::*;

/// The bounded tail of one session's output.
///
/// `total` is the absolute stream length and never decreases; `bytes` holds the newest `cap` of it.
/// The difference between the two is the earliest cursor the ring can still serve.
pub(super) struct Ring {
    pub(super) bytes: VecDeque<u8>,
    pub(super) total: u64,
    pub(super) cap: usize,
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
    pub(super) fn append(&mut self, chunk: &[u8]) {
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
    pub(super) fn read_from(
        &self,
        cursor: u64,
        limit: Option<usize>,
    ) -> Result<(Vec<u8>, u64), PtyError> {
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
pub(super) fn strip_ansi(input: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_keeps_the_newest_cap_bytes_and_refuses_lost_cursors() {
        let mut ring = Ring::new(8);
        ring.append(b"0123456789");

        assert_eq!(ring.total(), 10);
        assert_eq!(ring.earliest(), 2);
        assert!(
            matches!(
                ring.read_from(0, None),
                Err(PtyError::CursorTooOld {
                    cursor: 0,
                    earliest: 2
                })
            ),
            "bytes the ring dropped are not invented"
        );
        assert!(matches!(
            ring.read_from(11, None),
            Err(PtyError::CursorAhead {
                cursor: 11,
                total: 10
            })
        ));

        assert_eq!(
            ring.read_from(2, None).expect("the retained tail reads"),
            (b"23456789".to_vec(), 10)
        );
        assert_eq!(
            ring.read_from(9, None)
                .expect("a mid-tail cursor reads only what follows"),
            (b"9".to_vec(), 10)
        );
        assert_eq!(
            ring.read_from(10, None)
                .expect("a caught-up cursor reads nothing"),
            (Vec::new(), 10)
        );

        // A page is the oldest bytes from the cursor, and its cursor advances by exactly what it
        // carried — never to the ring's end.
        assert_eq!(
            ring.read_from(2, Some(3)).expect("a page reads"),
            (b"234".to_vec(), 5)
        );
        assert_eq!(
            ring.read_from(5, Some(100))
                .expect("a page larger than the tail reads the tail"),
            (b"56789".to_vec(), 10)
        );
        assert_eq!(
            ring.read_from(10, Some(1))
                .expect("a caught-up page is empty"),
            (Vec::new(), 10)
        );
        // The limit does not soften a refusal: a dropped cursor and a cursor past the end are the
        // same typed errors they are without one.
        assert!(matches!(
            ring.read_from(0, Some(1)),
            Err(PtyError::CursorTooOld { .. })
        ));
        assert!(matches!(
            ring.read_from(11, Some(1)),
            Err(PtyError::CursorAhead { .. })
        ));
    }

    #[test]
    fn a_screen_drops_the_escapes_a_terminal_would_consume() {
        let raw = b"\x1b[31mred\x1b[0m plain\r\n\x1b]0;title\x07after";
        assert_eq!(screen_text(raw, 10), "red plain\nafter");
    }

    #[test]
    fn a_screen_keeps_only_the_last_lines_a_person_would_see() {
        let raw = b"one\n\ntwo\nthree\n";
        assert_eq!(screen_text(raw, 2), "two\nthree");
        assert_eq!(screen_text(raw, 10), "one\n\ntwo\nthree");
        assert_eq!(screen_text(raw, 0), "");
    }

    #[test]
    fn a_screen_strips_an_osc_terminated_by_st() {
        let raw = b"a\x1b]8;;https://example.test\x1b\\b";
        assert_eq!(screen_text(raw, 10), "ab");
    }
}
