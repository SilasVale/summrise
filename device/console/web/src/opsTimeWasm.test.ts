// THE ORACLE FOR THE OPS TIME MIGRATION.
//
// `opsTime.ts`'s zone label, padded clock spelling and lease words now come from wasm
// (`ops_*_json` in device/console-logic). This file keeps the pre-migration TypeScript
// verbatim as the oracle and asserts the migrated functions answer exactly the same. The
// platform readings — local components and the zone offset, DST edges included — are taken
// from the same `Date` on both sides, so every assertion holds in any machine timezone;
// what is pinned is the UTC/local ruling, the zero-padding and the duration words.
import { describe, expect, it } from "vitest";
import { leaseText, opsClock, opsZone } from "./opsTime";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function oracleOpsZone(date: Date): "UTC" | "local" {
  return date.getTimezoneOffset() === 0 ? "UTC" : "local";
}

function oracleOpsClock(ms: number): string {
  const date = new Date(ms);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())} ${oracleOpsZone(date)}`;
}

function oracleLeaseText(ms: number): string {
  return ms > 0 && ms % 1000 === 0 ? `${ms / 1000} s` : `${ms} ms`;
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const instants: number[] = [
  0,
  Date.UTC(2026, 11, 7, 0, 59, 19),
  Date.UTC(2026, 0, 1, 0, 0, 0),
  Date.UTC(2026, 5, 15, 23, 59, 59),
  Date.UTC(1999, 11, 31, 23, 59, 59) + 999,
  -1,
  Date.UTC(2100, 6, 1, 12, 30, 45),
  Number.NaN
];

const leases: number[] = [
  0,
  -0,
  1,
  999,
  1000,
  1500,
  30_000,
  60_000,
  3_600_000,
  1_000_000,
  -5_000,
  -30_000,
  1500.5,
  0.5,
  123_456_789,
  Number.NaN,
  Number.POSITIVE_INFINITY,
  Number.NEGATIVE_INFINITY,
  1e15,
  Number.MAX_SAFE_INTEGER
];

describe("the wasm ops time decisions match the pre-migration TypeScript", () => {
  it.each(instants.map((ms, index) => [index, ms] as const))("opsZone instant %s", (_index, ms) => {
    expect(opsZone(new Date(ms))).toBe(oracleOpsZone(new Date(ms)));
  });

  it.each(instants.map((ms, index) => [index, ms] as const))("opsClock instant %s", (_index, ms) => {
    expect(opsClock(ms)).toBe(oracleOpsClock(ms));
    expect(opsClock(ms)).toMatch(/^\d{2}:\d{2}:\d{2} (UTC|local)$|^NaN:NaN:NaN local$/);
  });

  it.each(leases.map((ms, index) => [index, ms] as const))("leaseText case %s (%s)", (_index, ms) => {
    expect(leaseText(ms)).toBe(oracleLeaseText(ms));
  });

  it("names the zone of the moment read, at midnight and at the invalid date alike", () => {
    const midnight = new Date(Date.UTC(2026, 0, 1, 0, 0, 0));
    expect(opsClock(midnight.getTime())).toContain(` ${oracleOpsZone(midnight)}`);
    expect(opsZone(new Date(Number.NaN))).toBe("local");
  });
});
