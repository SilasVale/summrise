// THE ORACLE FOR THE TERMINAL PUMP PURE HELPERS.
//
// Five exported pure decisions of the three terminal pump modules now come from wasm
// (`terminal_*` in device/console-logic): the stream route, the write slicing, the two
// refused-cursor readings and the transcript file assembly. The pumps themselves — the
// EventSource wiring, the per-frame queue, the async read-and-retry — stay in TS. This
// file keeps the pre-migration implementations verbatim as the oracle; the encoding
// spellings, the export timestamp and the retained-size figure are seam facts on both sides.
import { describe, expect, it } from "vitest";
import { terminalSplitBoundsDecision } from "./logic";
import { splitWriteSlices, WRITE_SLICE_CHARS } from "./terminalOutput";
import { terminalStreamPath } from "./terminalStream";
import { earliestCursor, endCursor, RETAINED_BYTES, transcriptFile, type Transcript } from "./terminalTranscript";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function oracleStreamPath(deviceId: string, sessionId: string, from: number): string {
  const device = encodeURIComponent(deviceId);
  const session = encodeURIComponent(sessionId);
  return `/terminal/${device}/${session}/stream?from=${Math.max(0, Math.floor(from))}`;
}

function oracleSplitWriteSlices(text: string, size: number = WRITE_SLICE_CHARS): string[] {
  if (size <= 0) {
    return [text];
  }
  const slices: string[] = [];
  let start = 0;
  while (start < text.length) {
    let end = Math.min(start + size, text.length);
    if (end < text.length && end > start) {
      const code = text.charCodeAt(end);
      if (code >= 0xdc00 && code <= 0xdfff) {
        end -= 1;
      }
    }
    slices.push(text.slice(start, end));
    start = end;
  }
  return slices;
}

function oracleEarliestCursor(sentence: string): number | null {
  const match = /the cursor \d+ is older than the retained output, which starts at (\d+)/.exec(sentence);
  return match ? Number(match[1]) : null;
}

function oracleEndCursor(sentence: string): number | null {
  const match = /past the session's end \((\d+)\)/.exec(sentence);
  return match ? Number(match[1]) : null;
}

function oracleTranscriptFile(transcript: Transcript, meta: { session: string; at: Date }): string {
  const dropped =
    transcript.dropped === 0
      ? "dropped: none — the whole session is retained"
      : `dropped: ${transcript.dropped} bytes — older output is no longer retained and cannot be recovered`;
  return [
    "Summrise terminal transcript",
    `session: ${meta.session}`,
    `exported: ${meta.at.toISOString()}`,
    `range: bytes ${transcript.from}..${transcript.to} of this session's output`,
    `retained: the machine keeps the newest ${RETAINED_BYTES / (1024 * 1024)} MiB of a session's output`,
    dropped,
    "---",
    transcript.text
  ].join("\n");
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const pathCases: [string, string, number][] = [
  ["device-1", "session-1", 0],
  ["dev/ice", "ses sion", 4096.9],
  ["tööls", "😀", -12.5],
  ["d", "s", -0.5],
  ["d", "s", Number.NaN],
  ["d", "s", Number.POSITIVE_INFINITY]
];

const sliceCases: [string, number][] = [
  ["", 4],
  ["hello", 0],
  ["hello", -3],
  ["hello world", 5],
  ["abcd", 4],
  ["abcdefgh", 4],
  ["abc", 1],
  ["ab😀cd", 3],
  ["ab😀cd", 4],
  ["😀😀", 2],
  ["😀😀😀", 4],
  ["short", 4096]
];

const earliestSentences: string[] = [
  "terminal.read: the cursor 0 is older than the retained output, which starts at 4096",
  "the cursor 9007199254740991 is older than the retained output, which starts at 0008192",
  "The machine is unreachable: Failed to fetch.",
  "the cursor is older than the retained output, which starts at 5",
  "the cursor 7 is older than the retained output, which starts at ",
  "the cursor x is older than the retained output, which starts at 5; the cursor 1 is older than the retained output, which starts at 77",
  `the cursor 0 is older than the retained output, which starts at ${"9".repeat(400)}`,
  "past the session's end (4096)",
  ""
];

const endSentences: string[] = [
  "terminal.read: the cursor 9007199254740991 is past the session's end (4096)",
  "past the session's end (4096",
  "past the session's end ()",
  "past the session's end (many)",
  "the cursor 0 is older than the retained output, which starts at 4096",
  ""
];

const AT = new Date(Date.UTC(2026, 11, 7, 0, 59, 19));
const transcriptCases: { transcript: Transcript; session: string }[] = [
  { transcript: { text: "hello\nworld", from: 0, to: 11, dropped: 0 }, session: "s-1" },
  { transcript: { text: "", from: 4096, to: 8192, dropped: 4096 }, session: "s-2" },
  { transcript: { text: "tail", from: 8192, to: 8196, dropped: 4096.5 }, session: "s/3" }
];

describe("the wasm terminal pump helpers match the pre-migration TypeScript", () => {
  it.each(pathCases.map(([deviceId, sessionId, from], index) => [index, deviceId, sessionId, from] as const))(
    "terminalStreamPath case %s",
    (_index, deviceId, sessionId, from) => {
      expect(terminalStreamPath(deviceId, sessionId, from)).toBe(oracleStreamPath(deviceId, sessionId, from));
    }
  );

  it.each(sliceCases.map(([text, size], index) => [index, text, size] as const))("splitWriteSlices case %s", (_index, text, size) => {
    expect(splitWriteSlices(text, size)).toEqual(oracleSplitWriteSlices(text, size));
  });

  it("splitWriteSlices defaults to the write-slice budget", () => {
    const text = "x".repeat(WRITE_SLICE_CHARS + 10);
    expect(splitWriteSlices(text)).toEqual(oracleSplitWriteSlices(text));
    expect(splitWriteSlices(text)).toHaveLength(2);
  });

  it("bounds are the UTF-16 end offsets the pump slices its own text at", () => {
    expect(terminalSplitBoundsDecision("", 4)).toEqual([]);
    expect(terminalSplitBoundsDecision("hello world", 5)).toEqual([5, 10, 11]);
    expect(terminalSplitBoundsDecision("ab😀cd", 3)).toEqual([2, 5, 6]);
    expect(terminalSplitBoundsDecision("ab😀cd", 4)).toEqual([4, 6]);
    expect(terminalSplitBoundsDecision("😀😀😀", 4)).toEqual([4, 6]);
    expect(terminalSplitBoundsDecision("hello", 0)).toEqual([5]);
    expect(terminalSplitBoundsDecision("hello", -3)).toEqual([5]);
  });

  it("records the lone-surrogate difference: slicing the caller's text preserves it", () => {
    // Pre-migration the text crossed into Rust and came back through from_utf16_lossy, which
    // replaced an unpaired surrogate with U+FFFD. The bounds answer slices the caller's string,
    // so the only difference is that the unpaired unit survives. Terminal output is UTF-8
    // decoded and cannot contain one; the difference is recorded rather than silently accepted.
    const lone = "a\ud83db";
    expect(splitWriteSlices(lone, 4)).toEqual([lone]);
  });

  it.each(earliestSentences.map((sentence, index) => [index, sentence] as const))("earliestCursor case %s", (_index, sentence) => {
    expect(earliestCursor(sentence)).toBe(oracleEarliestCursor(sentence));
  });

  it.each(endSentences.map((sentence, index) => [index, sentence] as const))("endCursor case %s", (_index, sentence) => {
    expect(endCursor(sentence)).toBe(oracleEndCursor(sentence));
  });

  it.each(transcriptCases.map((scenario, index) => [index, scenario] as const))("transcriptFile case %s", (_index, scenario) => {
    const meta = { session: scenario.session, at: AT };
    expect(transcriptFile(scenario.transcript, meta)).toBe(oracleTranscriptFile(scenario.transcript, meta));
  });
});
