// THE ORACLE FOR THE EPOCH FACTS MIGRATION.
//
// `epochFacts.ts`'s decisions now come from wasm (`epoch_*` in device/console-logic). This file
// keeps the pre-migration TypeScript verbatim as the oracle and asserts the migrated functions
// answer exactly the same over a matrix. The oracle still calls the same `spanText`/`seenAgo`
// dependencies the old code called. Typed edges (a string where a number is declared) are not
// cases: they are outside the contract both versions were written for.
import { describe, expect, it } from "vitest";
import { spanText } from "./age";
import { seenAgo } from "./format";
import {
  aggregateControl,
  confirmedText,
  controlPending,
  durationText,
  epochLine,
  epochNumber,
  type ControlCounts,
  type EpochView
} from "./epochFacts";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function oracleEpochNumber(epoch: number | null | undefined): number | null {
  return typeof epoch === "number" && Number.isInteger(epoch) && epoch >= 0 ? epoch : null;
}

function oracleDurationText(ms: number | null | undefined): string | null {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms <= 0) return null;
  return spanText(ms);
}

function oracleUsableBound(ms: number | null | undefined): number | null {
  return typeof ms === "number" && Number.isFinite(ms) && ms > 0 ? ms : null;
}

function oracleConfirmedText(
  atMs: number | null | undefined,
  nowMs: number,
  boundMs?: number | null
): string | null {
  if (typeof atMs !== "number" || !Number.isFinite(atMs)) return null;
  const ageMs = Math.max(0, nowMs - atMs);
  const bound = oracleUsableBound(boundMs);
  if (bound !== null && ageMs > bound) return `more than ${spanText(bound)} ago`;
  return seenAgo(atMs, nowMs);
}

function oracleEpochLine(view: EpochView, nowMs: number, boundMs?: number | null): string | null {
  const epoch = oracleEpochNumber(view.epoch);
  if (epoch === null) return null;
  const confirmed = oracleConfirmedText(view.epoch_confirmed_at_ms, nowMs, boundMs);
  return `#${epoch}` + (confirmed === null ? "" : ` · confirmed ${confirmed}`);
}

function oracleControlPending(view: EpochView): boolean {
  return view.control_pending === true;
}

function oraclePositiveCount(value: number | undefined): number | null {
  return typeof value === "number" && Number.isInteger(value) && value > 0 ? value : null;
}

function oracleAggregateControl(counts: ControlCounts | null | undefined): string[] {
  if (counts === null || counts === undefined) return [];
  const stuck = oraclePositiveCount(counts.control_stuck);
  if (stuck !== null) {
    return [`${stuck} epoch ${stuck === 1 ? "fact" : "facts"} stuck past the delivery gate`];
  }
  const pending = oraclePositiveCount(counts.control_pending);
  if (pending !== null) {
    return [`${pending} epoch ${pending === 1 ? "fact" : "facts"} still being delivered`];
  }
  return [];
}

// ── The matrix ─────────────────────────────────────────────────────────────────────────────

describe("the wasm epoch facts match the pre-migration TypeScript", () => {
  it.each([
    undefined, null, 0, 12, 1e21, 1.5, -1, NaN, Infinity, -0
  ])("epochNumber(%s)", (epoch) => {
    expect(epochNumber(epoch)).toBe(oracleEpochNumber(epoch));
  });

  it.each([undefined, null, 0, -5, 1500, 59999, 61000, NaN, Infinity])("durationText(%s)", (ms) => {
    expect(durationText(ms)).toBe(oracleDurationText(ms));
  });

  it.each([
    [undefined, undefined],
    [null, null],
    [1000, undefined],
    [1000, null],
    [1000, 0],
    [1000, 500],
    [1000, NaN],
    [9000, 500],
    [NaN, 500],
    [1000, 1e9]
  ])("confirmedText(%s, %s)", (atMs, boundMs) => {
    expect(confirmedText(atMs, 5000, boundMs)).toBe(oracleConfirmedText(atMs, 5000, boundMs));
  });

  it.each([
    {},
    { epoch: 12 },
    { epoch: 12, epoch_confirmed_at_ms: 1000 },
    { epoch: 12, epoch_confirmed_at_ms: null },
    { epoch: null },
    { epoch: 12.5 },
    { epoch: 1e21 },
    { epoch: -0 },
    { epoch: 0, epoch_confirmed_at_ms: 4000, control_pending: true }
  ])("epochLine(%j)", (view) => {
    expect(epochLine(view, 5000, 500)).toBe(oracleEpochLine(view, 5000, 500));
    expect(epochLine(view, 5000, undefined)).toBe(oracleEpochLine(view, 5000, undefined));
  });

  it.each([{}, { control_pending: true }, { control_pending: false }, { control_pending: null }])(
    "controlPending(%j)",
    (view) => {
      expect(controlPending(view)).toBe(oracleControlPending(view));
    }
  );

  it.each([
    null,
    undefined,
    {},
    { control_stuck: 0, control_pending: 3 },
    { control_pending: 1 },
    { control_pending: 0 },
    { control_stuck: 1 },
    { control_stuck: 2 },
    { control_stuck: 2, control_pending: 5 },
    { control_stuck: 1.5 }
  ])("aggregateControl(%j)", (counts) => {
    expect(aggregateControl(counts)).toEqual(oracleAggregateControl(counts));
  });
});
