// Dual-run equivalence for the activityMerge.ts / auditTime.ts sentence migration to Rust/wasm.
//
// The oracle below is the pre-migration TypeScript wording, copied verbatim (capSentence,
// withheldClause, countOf, hubWindowSentence, windowLoadingSentence, matchClause) at the
// migration commit. The candidate is the same inputs through the wasm-backed exports of
// activityMerge.ts and auditTime.ts. Same input must give same output over the existing cases and
// the boundaries between them: the simple, at-limit and withheld forms, the machine clause, the
// filter clause, singulars and plurals, a bucket that is zero, a window with nothing drawable,
// and a hub whose fold has drawn everything.
// The oracle's own number spelling (grouped) is the wasm-backed helper format.ts already
// exports; it is not the module under test.
// The Rust unit tests in device/console-logic run the identical tables natively.
import { describe, expect, it } from "vitest";
import {
  capSentence,
  hubWindowSentence,
  windowLoadingSentence,
  type HubWindowCounts,
  type WindowCounts
} from "./activityMerge";
import { matchClause, type MatchCounts } from "./auditTime";
import { grouped } from "./format";

// ── Oracle: the pre-migration pure logic, verbatim ──────────────────────────────────────────

function oracleCountOf(count: number, one: string, many: string): string {
  return `${count} ${count === 1 ? one : many}`;
}

function oracleWithheldClause(counts: WindowCounts | null): string | null {
  if (counts === null) return null;
  const parts: string[] = [];
  if (counts.boundaries > 0) {
    parts.push(`${counts.boundaries} channel ${counts.boundaries === 1 ? "event" : "events"}`);
  }
  if (counts.repeats > 0) {
    parts.push(`${counts.repeats} ${counts.repeats === 1 ? "repeat" : "repeats"}`);
  }
  return parts.length === 0 ? null : `${parts.join(", ")} not drawn`;
}

function oracleCapSentence(
  limit = 1000,
  machine: string | null = null,
  fact: "capped" | "at-limit" = "capped",
  counts: WindowCounts | null = null,
  match: MatchCounts | null = null
): string {
  const kept = oracleMatchClause(match);
  const withKept = (sentence: string) => (kept === null ? sentence : `${sentence} ${kept}.`);
  const withheld = oracleWithheldClause(counts);
  if (counts !== null && withheld !== null) {
    const from = machine === null ? "" : ` from ${machine}`;
    const tail = fact === "capped" ? "; older ones are not on this page." : ".";
    return withKept(
      `Showing the newest ${counts.drawn} records of ${counts.fetched} fetched${from} (${withheld})${tail}`
    );
  }
  if (fact === "at-limit") {
    return withKept(`Showing the newest ${limit} records — the window's limit.`);
  }
  const from = machine === null ? "" : ` from ${machine}`;
  return withKept(`Showing the newest ${limit} records${from}; older ones are not on this page.`);
}

function oracleHubWindowSentence(counts: HubWindowCounts): string {
  const drawable = counts.client + counts.console + counts.unattributed;
  const shown = Math.max(0, Math.min(counts.shown, drawable));
  const buckets: string[] = [];
  if (counts.client > 0) buckets.push(oracleCountOf(counts.client, "client call", "client calls"));
  if (counts.console > 0) buckets.push(oracleCountOf(counts.console, "console read", "console reads"));
  if (counts.unattributed > 0) {
    buckets.push(
      oracleCountOf(counts.unattributed, "caller not recorded", "callers not recorded")
    );
  }
  const withheld: string[] = [];
  if (counts.polls > 0) withheld.push(oracleCountOf(counts.polls, "poll", "polls"));
  if (counts.boundaries > 0) {
    withheld.push(oracleCountOf(counts.boundaries, "channel event", "channel events"));
  }
  if (counts.repeats > 0) withheld.push(oracleCountOf(counts.repeats, "repeat", "repeats"));
  const parenthetical = [
    buckets.join(", "),
    withheld.length > 0 ? `${withheld.join(", ")} not drawn` : ""
  ]
    .filter((part) => part !== "")
    .join("; ");
  const head =
    drawable === 0
      ? "No record on this page can be drawn"
      : shown >= drawable
        ? `Showing all ${oracleCountOf(drawable, "record", "records")}`
        : `Showing the newest ${shown} of ${oracleCountOf(drawable, "record", "records")}`;
  return `${head}${parenthetical === "" ? "" : ` (${parenthetical})`}; older ones are not on this page.`;
}

function oracleWindowLoadingSentence(machine: string | null = null): string {
  return machine === null
    ? "Reading the fleet's window…"
    : `Reading ${machine}'s window…`;
}

function oracleMatchClause(match: MatchCounts | null): string | null {
  if (match === null || match.matched === match.drawn) return null;
  const noun = match.drawn === 1 ? "call matches" : "calls match";
  return `${grouped(match.matched)} of the ${grouped(match.drawn)} ${noun} the filters`;
}

// ── Cases: the existing suite's tables and the boundaries between them ─────────────────────

type CapCase = {
  name: string;
  limit?: number;
  machine?: string | null;
  fact?: "capped" | "at-limit";
  counts?: WindowCounts | null;
  match?: MatchCounts | null;
};

const capCases: CapCase[] = [
  { name: "the default sentence" },
  { name: "a named machine", machine: "workshop" },
  { name: "the fleet's window", machine: null },
  { name: "the window's limit", fact: "at-limit" },
  { name: "a limit that is not the default", limit: 250 },
  {
    name: "the measured withheld window",
    fact: "at-limit",
    counts: { fetched: 1000, drawn: 949, boundaries: 34, repeats: 17 }
  },
  {
    name: "a cut window from one machine",
    machine: "workshop",
    fact: "capped",
    counts: { fetched: 1000, drawn: 977, boundaries: 6, repeats: 17 }
  },
  {
    name: "one withheld boundary",
    fact: "at-limit",
    counts: { fetched: 1000, drawn: 999, boundaries: 1, repeats: 0 }
  },
  {
    name: "one withheld repeat",
    fact: "at-limit",
    counts: { fetched: 1000, drawn: 999, boundaries: 0, repeats: 1 }
  },
  {
    name: "nothing withheld",
    fact: "at-limit",
    counts: { fetched: 1000, drawn: 1000, boundaries: 0, repeats: 0 }
  },
  {
    name: "a filter beside the window",
    machine: "workshop",
    counts: { fetched: 1040, drawn: 993, boundaries: 0, repeats: 47 },
    match: { matched: 44, drawn: 993 }
  },
  { name: "a filter that kept every line", fact: "at-limit", match: { matched: 1000, drawn: 1000 } },
  { name: "a filter that kept none", match: { matched: 0, drawn: 29 } },
  { name: "a filter on a single call", match: { matched: 0, drawn: 1 } }
];

describe("capSentence matches the pre-migration wording", () => {
  for (const testCase of capCases) {
    it(testCase.name, () => {
      expect(
        capSentence(
          testCase.limit,
          testCase.machine,
          testCase.fact,
          testCase.counts,
          testCase.match
        )
      ).toBe(
        oracleCapSentence(
          testCase.limit,
          testCase.machine,
          testCase.fact,
          testCase.counts,
          testCase.match
        )
      );
    });
  }
});

describe("matchClause matches the pre-migration wording", () => {
  for (const match of [
    null,
    { matched: 5, drawn: 5 },
    { matched: 1, drawn: 1 },
    { matched: 44, drawn: 993 },
    { matched: 0, drawn: 1 },
    { matched: 0, drawn: 0 }
  ]) {
    it(JSON.stringify(match), () => {
      expect(matchClause(match)).toBe(oracleMatchClause(match));
    });
  }
});

const hubCases: HubWindowCounts[] = [
  { client: 283, console: 580, unattributed: 111, polls: 0, boundaries: 9, repeats: 21, shown: 60 },
  { client: 283, console: 580, unattributed: 111, polls: 0, boundaries: 9, repeats: 21, shown: 974 },
  { client: 283, console: 580, unattributed: 111, polls: 0, boundaries: 9, repeats: 21, shown: 2000 },
  { client: 977, console: 0, unattributed: 0, polls: 0, boundaries: 6, repeats: 17, shown: 60 },
  { client: 283, console: 580, unattributed: 111, polls: 7, boundaries: 9, repeats: 21, shown: 974 },
  { client: 1, console: 1, unattributed: 1, polls: 1, boundaries: 1, repeats: 1, shown: 1 },
  { client: 0, console: 0, unattributed: 0, polls: 2, boundaries: 0, repeats: 0, shown: 0 },
  { client: 0, console: 0, unattributed: 0, polls: 0, boundaries: 0, repeats: 0, shown: 0 }
];

describe("hubWindowSentence matches the pre-migration wording", () => {
  for (const [index, counts] of hubCases.entries()) {
    it(`case ${index}`, () => {
      expect(hubWindowSentence(counts)).toBe(oracleHubWindowSentence(counts));
    });
  }
});

describe("windowLoadingSentence matches the pre-migration wording", () => {
  for (const machine of [null, "workshop"] as const) {
    it(String(machine), () => {
      expect(windowLoadingSentence(machine)).toBe(oracleWindowLoadingSentence(machine));
    });
  }
});
