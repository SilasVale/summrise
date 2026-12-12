// Dual-run equivalence for the joinMarks.ts migration to Rust/wasm.
//
// The oracle below is the pre-migration TypeScript pure logic, copied verbatim
// (joinTraces / joinKind / joinCounts / joinSentence) at the migration commit. The candidate is the
// same inputs through the wasm-backed exports of joinMarks.ts. Same input must give same output
// over the existing cases and the boundaries between them: the draw order and the cap of the trace
// list, the deduplication that does not grow the set, the bounded scan that downgrades only the
// negative, the journal-less answer, the counts of a trace the map does not mention, and the
// sentence's singular/plural/both-deviations shapes with and without the console's reason.
// The Rust unit tests in device/console-logic run the identical tables natively.
import { describe, expect, it } from "vitest";
import type { AuditLine, JoinAnswer } from "./api";
import {
  JOIN_TRACES,
  joinCounts,
  joinKind,
  joinSentence,
  joinTraces,
  type JoinCounts,
  type JoinKind
} from "./joinMarks";

// ── Oracle: the pre-migration pure logic, verbatim ──────────────────────────────────────────

function oracleJoinTraces(lines: readonly AuditLine[]): string[] {
  const seen = new Set<string>();
  for (const line of lines) {
    if (line.kind !== "mcp") continue;
    const trace = typeof line.trace === "string" ? line.trace : "";
    if (trace === "") continue;
    seen.add(trace);
    if (seen.size >= JOIN_TRACES) break;
  }
  return [...seen];
}

function oracleJoinKind(answer: JoinAnswer | null, trace: string): JoinKind {
  if (answer === null) return "unknown";
  if (answer.unknown || !answer.journal) return "unknown";
  if (answer.joined.includes(trace)) return "one";
  if (answer.missing.includes(trace)) return answer.bounded ? "unknown" : "console";
  return "unknown";
}

function oracleJoinCounts(
  traces: readonly string[],
  kinds: ReadonlyMap<string, JoinKind>
): JoinCounts {
  const counts: JoinCounts = { one: 0, console: 0, unknown: 0, asked: traces.length };
  for (const trace of traces) {
    const kind = kinds.get(trace) ?? "unknown";
    counts[kind] += 1;
  }
  return counts;
}

function oracleJoinSentence(counts: JoinCounts, error: string | null = null): string | null {
  if (counts.asked === 0) return null;
  if (counts.console === 0 && counts.unknown === 0) return null;
  if (counts.asked === 1) {
    return counts.console === 1
      ? "This call is in this console's record only — the machine's journal no longer holds it."
      : `This call was not checked against the machine's journal${error === null ? "" : `: ${error}`}.`;
  }
  const clauses: string[] = [];
  if (counts.console > 0) {
    const verb = counts.console === 1 ? "is" : "are";
    const them = counts.console === 1 ? "it" : "them";
    clauses.push(
      `${counts.console} of these ${counts.asked} calls ${verb} in this console's record only ` +
        `— the machine's journal no longer holds ${them}`
    );
  }
  if (counts.unknown > 0) {
    const why = error === null ? "" : `: ${error}`;
    clauses.push(
      `${counts.unknown} ${counts.unknown === 1 ? "was" : "were"} not checked against the ` +
        `machine's journal${why}`
    );
  }
  return `${clauses.join("; ")}.`;
}

// ── Cases: the existing suite's tables and the boundaries between them ─────────────────────

function line(over: Partial<AuditLine> = {}): AuditLine {
  return {
    ts_ms: 1,
    kind: "mcp",
    device_id: "d".repeat(64),
    status: 200,
    tool: "files.read",
    ...over
  };
}

function answer(over: Partial<JoinAnswer> = {}): JoinAnswer {
  return {
    device: "d".repeat(64),
    asked: 0,
    joined: [],
    missing: [],
    unknown: false,
    journal: true,
    bounded: false,
    oldest_seq: 1,
    last_seq: 9,
    read_at_ms: 1,
    ...over
  };
}

describe("joinTraces matches the pre-migration logic", () => {
  const cases: Array<[string, AuditLine[]]> = [
    [
      "the calls' own traces in draw order",
      [
        line({ trace: "console-1", ts_ms: 30 }),
        line({ trace: "console-2", ts_ms: 20 }),
        line({ trace: "console-1", ts_ms: 10 })
      ]
    ],
    [
      "every row that proxied nothing",
      [
        line({ kind: "grant", trace: "console-1" }),
        line({ kind: "token" }),
        line({ kind: "device", tool: "device.joined" }),
        line({ kind: "mcp", trace: "" }),
        line({ kind: "mcp" }),
        line({ kind: "mcp", trace: "console-9" })
      ]
    ],
    ["an empty window", []],
    [
      "exactly the cap",
      Array.from({ length: JOIN_TRACES }, (_, index) => line({ trace: `console-${index}` }))
    ],
    [
      "one over the cap",
      Array.from({ length: JOIN_TRACES + 1 }, (_, index) => line({ trace: `console-${index}` }))
    ],
    [
      "duplicates that never grow the set",
      [
        ...Array.from({ length: JOIN_TRACES }, () => line({ trace: "dup" })),
        line({ trace: "after" })
      ]
    ]
  ];
  for (const [name, lines] of cases) {
    it(name, () => {
      expect(joinTraces(lines)).toEqual(oracleJoinTraces(lines));
    });
  }
});

describe("joinKind matches the pre-migration logic", () => {
  const cases: Array<[string, JoinAnswer | null, string]> = [
    ["no answer yet", null, "a"],
    ["a failed answer", answer({ unknown: true, reason: "unknown_tool" }), "a"],
    ["a machine with no journal", answer({ journal: false, oldest_seq: 0, last_seq: 0 }), "a"],
    ["a trace the machine still holds", answer({ asked: 1, joined: ["a"] }), "a"],
    ["a trace the journal rotated away", answer({ asked: 1, missing: ["a"] }), "a"],
    ["a bounded scan that did not find it", answer({ missing: ["a"], bounded: true }), "a"],
    ["a bounded scan that did find it", answer({ joined: ["a"], bounded: true }), "a"],
    ["a trace the answer does not mention", answer({ asked: 1, joined: [], missing: [] }), "a"],
    ["another trace's answer", answer({ joined: ["b"], missing: ["c"] }), "a"]
  ];
  for (const [name, given, trace] of cases) {
    it(name, () => {
      expect(joinKind(given, trace)).toBe(oracleJoinKind(given, trace));
    });
  }
});

describe("joinCounts matches the pre-migration logic", () => {
  const cases: Array<[string, string[], Map<string, JoinKind>]> = [
    [
      "every kind and a trace the map does not mention",
      ["a", "b", "c", "d"],
      new Map<string, JoinKind>([
        ["a", "one"],
        ["b", "console"],
        ["c", "unknown"]
      ])
    ],
    ["nothing asked", [], new Map()],
    ["one trace", ["a"], new Map([["a", "console"]])]
  ];
  for (const [name, traces, kinds] of cases) {
    it(name, () => {
      expect(joinCounts(traces, kinds)).toEqual(oracleJoinCounts(traces, kinds));
    });
  }
});

describe("joinSentence matches the pre-migration logic", () => {
  const cases: Array<[string, JoinCounts, string | null | undefined]> = [
    ["every call joined", { one: 12, console: 0, unknown: 0, asked: 12 }, undefined],
    ["nothing to ask", { one: 0, console: 0, unknown: 0, asked: 0 }, undefined],
    [
      "calls only the console holds",
      { one: 9, console: 3, unknown: 0, asked: 12 },
      undefined
    ],
    ["one such call", { one: 1, console: 1, unknown: 0, asked: 2 }, undefined],
    ["unchecked calls", { one: 4, console: 0, unknown: 2, asked: 6 }, undefined],
    ["both deviations", { one: 2, console: 3, unknown: 1, asked: 6 }, undefined],
    ["a window of one lost call", { one: 0, console: 1, unknown: 0, asked: 1 }, undefined],
    ["a window of one unchecked call", { one: 0, console: 0, unknown: 1, asked: 1 }, undefined],
    [
      "a reason for the unchecked calls",
      { one: 0, console: 0, unknown: 3, asked: 3 },
      "the machine is not connected"
    ],
    [
      "a reason in the singular",
      { one: 0, console: 0, unknown: 1, asked: 1 },
      "the machine did not answer in time"
    ],
    ["no reason given", { one: 0, console: 0, unknown: 2, asked: 2 }, null],
    [
      "a reason that belongs only to the unchecked",
      { one: 0, console: 2, unknown: 0, asked: 2 },
      "the machine is not connected"
    ]
  ];
  for (const [name, counts, error] of cases) {
    it(name, () => {
      expect(joinSentence(counts, error)).toBe(oracleJoinSentence(counts, error));
    });
  }
});
