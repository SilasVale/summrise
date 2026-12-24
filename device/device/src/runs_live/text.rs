//! Decoding a run's captured stdio into the UTF-8 text the desktop and AI clients read.
//!
//! A child process on Windows writes redirected stdout/stderr in the console's code page — CP936
//! on a Chinese Windows — not in UTF-8. Decoding those bytes as UTF-8 turns a PowerShell message
//! or a Chinese path (`NP系列`) into U+FFFD replacement characters: the mojibake a person sees in
//! the Run window and an AI client receives from `runs.exec`. This module is the one decoder for
//! that text, shared by the recorded result, the history preview and the live output stream.
//!
//! The policy is deliberately small:
//!
//! * ASCII and valid UTF-8 pass through unchanged. A stream that is valid UTF-8 is taken as UTF-8,
//!   so a tool that writes UTF-8 stays readable.
//! * A stream with invalid UTF-8 is decoded with the active Windows console output code page
//!   (`GetConsoleOutputCP` when a console is attached, otherwise the system ANSI code page), with
//!   the OEM code page as a fallback. On non-Windows systems there is no console code page: UTF-8
//!   is decoded strictly and invalid bytes keep the old lossy replacement.
//!
//! The decoder is incremental so live capture can publish a run's text while the command is still
//! running: bytes that may begin an incomplete character are held until the rest arrives. The
//! encoding is chosen once per stream on the first non-ASCII run; a legacy stream is decided as
//! soon as the run is not valid UTF-8, and a short run that is still valid keeps waiting until
//! enough bytes arrived or the stream ends. In practice Chinese GBK text is invalid UTF-8 within
//! its first character or two, so the first legacy read decides the stream immediately.

use std::mem;

/// How many bytes an undecided stream buffers after its first non-ASCII byte before accepting the
/// run as UTF-8. A short valid-looking run is decided at end of stream instead.
const SNIFF_BYTES: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Undecided,
    Utf8,
    Legacy,
}

/// The platform encoding's two byte-level operations: decode a run of complete characters and
/// report how many trailing bytes may start an incomplete character. A struct rather than free
/// functions so a test can inject a deterministic code page on any host.
#[derive(Clone, Copy)]
struct LegacyCodec {
    decode: fn(&[u8]) -> String,
    tail: fn(&[u8]) -> usize,
}

impl LegacyCodec {
    fn platform() -> Self {
        Self {
            decode: decode_legacy,
            tail: incomplete_tail,
        }
    }
}

/// One stream's incremental decoder: bytes that may be an incomplete character or an undecided
/// encoding are held in `pending` until the next read or [`StreamDecoder::finish`].
pub(crate) struct StreamDecoder {
    mode: Mode,
    pending: Vec<u8>,
    legacy: LegacyCodec,
}

impl StreamDecoder {
    pub(crate) fn new() -> Self {
        Self {
            mode: Mode::Undecided,
            pending: Vec::new(),
            legacy: LegacyCodec::platform(),
        }
    }

    #[cfg(test)]
    fn with_legacy(decode: fn(&[u8]) -> String, tail: fn(&[u8]) -> usize) -> Self {
        Self {
            mode: Mode::Undecided,
            pending: Vec::new(),
            legacy: LegacyCodec { decode, tail },
        }
    }

    /// Decode the next read of the stream and return the text that is complete now. Bytes that
    /// may begin an incomplete character are held for the next read or [`Self::finish`].
    pub(crate) fn push(&mut self, bytes: &[u8]) -> String {
        if bytes.is_empty() {
            return String::new();
        }
        match self.mode {
            Mode::Utf8 => decode_utf8_continuation(&mut self.pending, bytes),
            Mode::Legacy => decode_legacy_continuation(&mut self.pending, bytes, self.legacy),
            Mode::Undecided => self.push_undecided(bytes),
        }
    }

    /// Decode what remains at the end of the stream. An incomplete trailing UTF-8 sequence becomes
    /// the same replacement character a lossy decode produces; an undecided stream is tried as
    /// UTF-8 (when valid or only incomplete at the end) and otherwise as the platform encoding.
    pub(crate) fn finish(&mut self) -> String {
        let pending = mem::take(&mut self.pending);
        if pending.is_empty() {
            return String::new();
        }
        match self.mode {
            Mode::Legacy => (self.legacy.decode)(&pending),
            Mode::Utf8 => String::from_utf8_lossy(&pending).into_owned(),
            Mode::Undecided => match std::str::from_utf8(&pending) {
                Ok(text) => text.to_owned(),
                Err(error) if error.error_len().is_none() => {
                    String::from_utf8_lossy(&pending).into_owned()
                }
                Err(_) => (self.legacy.decode)(&pending),
            },
        }
    }

    fn push_undecided(&mut self, bytes: &[u8]) -> String {
        let mut out = String::new();
        // ASCII before the first non-ASCII byte is emitted at once: every candidate encoding
        // agrees on it. While an earlier non-ASCII run is still pending, later bytes (ASCII
        // included) must join it so the output can never overtake undecided input.
        match bytes.iter().position(|byte| *byte >= 0x80) {
            None => {
                if self.pending.is_empty() {
                    out.push_str(
                        std::str::from_utf8(bytes).expect("a byte slice below 0x80 is UTF-8"),
                    );
                } else {
                    self.pending.extend_from_slice(bytes);
                }
            }
            Some(index) => {
                if self.pending.is_empty() && index > 0 {
                    out.push_str(
                        std::str::from_utf8(&bytes[..index])
                            .expect("a byte slice below 0x80 is UTF-8"),
                    );
                } else {
                    self.pending.extend_from_slice(&bytes[..index]);
                }
                self.pending.extend_from_slice(&bytes[index..]);
            }
        }
        if self.pending.is_empty() {
            return out;
        }
        // Decide from the whole pending run. An invalid UTF-8 sequence is definitive: the stream
        // is a legacy code page from here on. An incomplete tail may just be the next read's
        // first half, so it waits unless enough valid bytes have already arrived.
        let valid_so_far = match std::str::from_utf8(&self.pending) {
            Ok(_) => true,
            Err(error) => {
                if error.error_len().is_some() {
                    self.mode = Mode::Legacy;
                    let pending = mem::take(&mut self.pending);
                    out.push_str(&decode_legacy_continuation(
                        &mut self.pending,
                        &pending,
                        self.legacy,
                    ));
                    return out;
                }
                false
            }
        };
        if valid_so_far && self.pending.len() >= SNIFF_BYTES {
            self.mode = Mode::Utf8;
            let pending = mem::take(&mut self.pending);
            out.push_str(&decode_utf8_continuation(&mut self.pending, &pending));
        }
        out
    }
}

/// Decode one complete captured stream with the same policy as the incremental decoder.
pub(crate) fn decode_all(bytes: &[u8]) -> String {
    let mut decoder = StreamDecoder::new();
    let mut text = decoder.push(bytes);
    text.push_str(&decoder.finish());
    text
}

/// Decode UTF-8 bytes chunk by chunk, holding a trailing incomplete character for the next read
/// and replacing an invalid sequence with one replacement character.
fn decode_utf8_continuation(pending: &mut Vec<u8>, bytes: &[u8]) -> String {
    if pending.is_empty() {
        if let Ok(text) = std::str::from_utf8(bytes) {
            return text.to_owned();
        }
    }
    let mut buf = mem::take(pending);
    buf.extend_from_slice(bytes);
    let mut out = String::new();
    let mut rest: &[u8] = &buf;
    loop {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                out.push_str(text);
                break;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                out.push_str(
                    std::str::from_utf8(&rest[..valid]).expect("the prefix reported as valid"),
                );
                match error.error_len() {
                    None => {
                        *pending = rest[valid..].to_vec();
                        break;
                    }
                    Some(len) => {
                        out.push('\u{fffd}');
                        rest = &rest[valid + len..];
                    }
                }
            }
        }
    }
    out
}

/// Decode legacy-code-page bytes chunk by chunk, holding a trailing double-byte lead byte for the
/// next read.
fn decode_legacy_continuation(pending: &mut Vec<u8>, bytes: &[u8], legacy: LegacyCodec) -> String {
    if pending.is_empty() {
        let tail = (legacy.tail)(bytes);
        if tail == 0 {
            return (legacy.decode)(bytes);
        }
        *pending = bytes[bytes.len() - tail..].to_vec();
        return (legacy.decode)(&bytes[..bytes.len() - tail]);
    }
    let mut buf = mem::take(pending);
    buf.extend_from_slice(bytes);
    let tail = (legacy.tail)(&buf);
    let split = buf.len() - tail;
    let out = (legacy.decode)(&buf[..split]);
    *pending = buf[split..].to_vec();
    out
}

#[cfg(windows)]
fn decode_legacy(bytes: &[u8]) -> String {
    summrise_winsys::decode_console_output(bytes)
        .unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(not(windows))]
fn decode_legacy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(windows)]
fn incomplete_tail(bytes: &[u8]) -> usize {
    summrise_winsys::incomplete_tail(bytes)
}

#[cfg(not(windows))]
fn incomplete_tail(_bytes: &[u8]) -> usize {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny stand-in for CP936: maps the four bytes of "系列" and otherwise replaces each byte.
    fn fake_gbk(bytes: &[u8]) -> String {
        let mut out = String::new();
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index..].starts_with(&[0xCF, 0xB5]) {
                out.push('系');
                index += 2;
            } else if bytes[index..].starts_with(&[0xC1, 0xD0]) {
                out.push('列');
                index += 2;
            } else if bytes[index] < 0x80 {
                out.push(bytes[index] as char);
                index += 1;
            } else {
                out.push('\u{fffd}');
                index += 1;
            }
        }
        out
    }

    fn fake_gbk_tail(bytes: &[u8]) -> usize {
        // "系" CF B5 is complete; treat a lone lead byte as incomplete for the split test.
        usize::from(bytes.last().is_some_and(|byte| *byte == 0xB5))
    }

    #[test]
    fn ascii_and_valid_utf8_are_unchanged() {
        assert_eq!(decode_all(b"plain ascii\n"), "plain ascii\n");
        assert_eq!(decode_all("中文路径".as_bytes()), "中文路径");
        let mut decoder = StreamDecoder::new();
        let mut text = decoder.push("中文".as_bytes());
        text.push_str(&decoder.finish());
        assert_eq!(text, "中文");
    }

    #[test]
    fn a_utf8_character_split_across_reads_survives() {
        let bytes = "A中文B".as_bytes();
        let split = 1 + 1; // inside the first three-byte character
        let mut decoder = StreamDecoder::new();
        let mut text = decoder.push(&bytes[..split]);
        assert_eq!(text, "A", "the incomplete character is held, not replaced");
        text.push_str(&decoder.push(&bytes[split..]));
        text.push_str(&decoder.finish());
        assert_eq!(text, "A中文B");
    }

    #[test]
    fn a_legacy_stream_is_decoded_with_the_code_page_not_as_utf8() {
        // CP936 "NP系列\n": "系" (CF B5) happens to be valid UTF-8 (U+03F5); "列" (C1 D0) is not,
        // so the stream must be legacy, never "NPϵ".
        let bytes = [b'N', b'P', 0xCF, 0xB5, 0xC1, 0xD0, b'\n'];
        let mut decoder = StreamDecoder::with_legacy(fake_gbk, fake_gbk_tail);
        let mut text = decoder.push(&bytes);
        text.push_str(&decoder.finish());
        assert_eq!(text, "NP系列\n");
    }

    #[test]
    fn a_legacy_stream_split_inside_a_pair_survives() {
        // First read ends after the GBK lead byte of "系"; the pair is held, not replaced.
        let mut decoder = StreamDecoder::with_legacy(fake_gbk, fake_gbk_tail);
        let first = decoder.push(&[b'A', 0xCF]);
        assert_eq!(first, "A");
        let mut text = decoder.push(&[0xB5, 0xC1, 0xD0]);
        text.push_str(&decoder.finish());
        assert_eq!(text, "系列");
    }

    #[test]
    fn a_short_legacy_run_is_decided_when_the_invalid_sequence_arrives() {
        // Two bytes that are invalid UTF-8 ("中" in CP936: D6 D0) decide legacy on the first read.
        let mut decoder = StreamDecoder::with_legacy(fake_gbk, fake_gbk_tail);
        let out = decoder.push(&[0xD6, 0xD0]);
        assert_eq!(
            out, "\u{fffd}\u{fffd}",
            "the fake codec renders unknown bytes"
        );
        assert_eq!(decoder.finish(), "");
    }

    #[test]
    fn an_undecided_valid_utf8_run_flushes_at_end_of_stream() {
        let mut decoder = StreamDecoder::new();
        // Three bytes of valid UTF-8, below the sniff limit.
        let first = decoder.push("系".as_bytes());
        assert_eq!(first, "");
        assert_eq!(decoder.finish(), "系");
    }

    #[test]
    fn a_sniffed_utf8_run_starts_streaming_after_enough_bytes() {
        let text = "中文".repeat(12); // 72 bytes, above SNIFF_BYTES
        let mut decoder = StreamDecoder::new();
        let out = decoder.push(text.as_bytes());
        assert_eq!(out, text, "a long valid run is accepted and emitted");
        assert_eq!(decoder.finish(), "");
    }

    #[test]
    fn the_window_platform_decoder_still_handles_ascii_and_a_short_text() {
        // The real platform codec is exercised by the unit tests below winsys and by the runs
        // tests on Windows; here the decoder policy is proven with an injected code page.
        let mut decoder = StreamDecoder::new();
        let mut text = decoder.push(b"EXISTS=True\r\n");
        text.push_str(&decoder.finish());
        assert_eq!(text, "EXISTS=True\r\n");
    }
}
