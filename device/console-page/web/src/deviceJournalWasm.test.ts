// Dual-run equivalence for the Device strip's journal migration.
//
// The oracle below is the pre-migration TypeScript, copied verbatim from
// DevicePageShell.tsx at 718fe1a2 (JOURNAL_LIMIT and deviceJournal). The candidate is
// the wasm-backed `deviceJournal`, which now filters, orders and bounds in Rust
// (`device_journal_indexes_json`) and maps the indexes back to the caller's rows.
// Same input must give the same rows in the same order over the existing cases and
// the boundaries between them: no machine named, another machine's rows, snapshot
// rows without `live`, non-session kinds, ties and NaN clocks (JS's comparator treats
// them as equal, so the stable order decides), and the twenty-row bound.
import { describe, expect, it } from "vitest";
import { deviceJournal } from "./DevicePageShell";
import type { LiveLine } from "./liveActivity";

// ── Oracle: the pre-migration pure logic, verbatim ─────────────────────────────────────────

const JOURNAL_LIMIT = 20;

function oracleDeviceJournal(
  lines: readonly LiveLine[],
  deviceId: string | null | undefined
): LiveLine[] {
  if (!deviceId) return [];
  return lines
    .filter(
      (line) => line.live === true && line.kind === "session" && line.device_id === deviceId
    )
    .sort((a, b) => b.ts_ms - a.ts_ms)
    .slice(0, JOURNAL_LIMIT);
}

// ── The inputs ──────────────────────────────────────────────────────────────────────────────

const line = (fields: Partial<LiveLine> & { sentence: string }): LiveLine => ({
  ts_ms: 0,
  kind: "session",
  status: 200,
  ...fields
});

/** A deterministic generator, so a failure is reproducible from the seed alone. */
function rng(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state / 4294967296;
  };
}

const rand = rng(0x5eed);
const generated: LiveLine[] = Array.from({ length: 200 }, (_, index) => {
  const roll = rand();
  return line({
    ts_ms: index % 9 === 0 ? 500 : Math.floor(rand() * 4000) - 1000,
    kind: roll < 0.45 ? "session" : roll < 0.7 ? "mcp" : "grant",
    device_id: roll < 0.5 ? "d1" : roll < 0.75 ? "d2" : undefined,
    live: roll < 0.55 ? true : roll < 0.8 ? false : undefined,
    sentence: `generated ${index}`
  });
});

const boundary: LiveLine[] = [
  line({ ts_ms: Number.NaN, device_id: "d1", live: true, sentence: "nan first" }),
  line({ ts_ms: 100, device_id: "d1", live: true, sentence: "after nan" }),
  line({ ts_ms: 100, device_id: "d1", live: true, sentence: "duplicate 100 a" }),
  line({ ts_ms: 100, device_id: "d1", live: true, sentence: "duplicate 100 b" }),
  line({ ts_ms: -5, device_id: "d1", live: true, sentence: "negative clock" }),
  line({ ts_ms: 3.5, device_id: "d1", live: true, sentence: "fractional clock" }),
  line({ ts_ms: 7, kind: "mcp", device_id: "d1", live: true, sentence: "mcp row" }),
  line({ ts_ms: 8, device_id: "d2", live: true, sentence: "other machine" }),
  line({ ts_ms: 9, device_id: "d1", live: false, sentence: "snapshot row" }),
  line({ ts_ms: 10, device_id: "d1", sentence: "no live flag" }),
  line({ ts_ms: 11, device_id: "", live: true, sentence: "empty device id" }),
  line({ ts_ms: 12, device_id: "d1", live: true, sentence: "β 非 ASCII sentence" })
];

const many: LiveLine[] = Array.from({ length: 25 }, (_, index) =>
  line({ ts_ms: 1000 + index, device_id: "d1", live: true, sentence: `many ${index}` })
);

const cases: Array<{ name: string; lines: readonly LiveLine[]; deviceId: string | null | undefined }> = [
  { name: "keeps this machine's watched rows, newest first", lines: generated, deviceId: "d1" },
  { name: "reads a second machine by its own id", lines: generated, deviceId: "d2" },
  { name: "a device id no line names is an empty strip", lines: generated, deviceId: "d3" },
  { name: "null names no machine", lines: generated, deviceId: null },
  { name: "undefined names no machine", lines: generated, deviceId: undefined },
  { name: "an empty name is no machine", lines: generated, deviceId: "" },
  { name: "no lines at all", lines: [], deviceId: "d1" },
  { name: "ties, NaN, negative and fractional clocks", lines: boundary, deviceId: "d1" },
  { name: "twenty-five rows are cut to the newest twenty", lines: many, deviceId: "d1" }
];

// ── The equivalence ────────────────────────────────────────────────────────────────────────

describe("deviceJournal wasm dual-run", () => {
  for (const { name, lines, deviceId } of cases) {
    it(name, () => {
      const sentences = (rows: readonly LiveLine[]) => rows.map((row) => row.sentence);
      expect(sentences(deviceJournal(lines, deviceId))).toEqual(
        sentences(oracleDeviceJournal(lines, deviceId))
      );
    });
  }

  it("returns the caller's own row objects, not copies", () => {
    const rows = deviceJournal(many, "d1");
    expect(rows.length).toBe(JOURNAL_LIMIT);
    expect(rows[0]).toBe(many[many.length - 1]);
  });

  it("does not reorder the caller's array", () => {
    const input = [...boundary];
    const before = input.map((row) => row.sentence);
    deviceJournal(input, "d1");
    expect(input.map((row) => row.sentence)).toEqual(before);
  });
});
