// Dual-run equivalence for the format.ts / age.ts migration to Rust/wasm.
//
// The oracle below is the pre-migration TypeScript pure logic, copied verbatim
// (grouped / clockTime / clockTimeSeconds / isoDate / exactMoment /
// coverageClause / callsLine / seenAgo / lastHeardMs / presenceText /
// shortDeviceName from format.ts, age / compactAge / spanText from age.ts) at
// the migration commit. The candidate is the same inputs through the
// wasm-backed exports (format.ts / age.ts over the logic.ts seam). Same input
// must give same output over the existing cases and the boundaries between
// them, including the JS quirks the Rust mirror spells out (Math.round halves,
// Math.max(0, NaN), JS number spelling in the grouping regex, NaN clocks).
// The Rust unit tests in device/console-logic run the identical tables
// natively. `message` stays TypeScript (an `instanceof Error` check is a
// platform identity, not a decision); its oracle pins that it did not move.
import { describe, expect, it } from "vitest";
import { age as candidateDurationAge, compactAge, spanText } from "./age";
import {
  callsLine,
  clockTime,
  clockTimeSeconds,
  coverageClause,
  exactMoment,
  grouped,
  isoDate,
  lastHeardMs,
  message,
  presenceText,
  seenAgo,
  shortDeviceName,
  type DayCoverage,
} from "./format";

// ── Oracle: the pre-migration pure logic, verbatim ──────────────────────────────────────────

function oraclePad(value: number): string {
  return String(value).padStart(2, "0");
}

function oracleGrouped(count: number): string {
  return String(count).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

function oracleClockTime(ts: number): string {
  const date = new Date(ts);
  return `${oraclePad(date.getHours())}:${oraclePad(date.getMinutes())}`;
}

function oracleClockTimeSeconds(ts: number): string {
  const date = new Date(ts);
  return `${oracleClockTime(ts)}:${oraclePad(date.getSeconds())}`;
}

function oracleIsoDate(ts: number): string {
  const at = new Date(ts);
  return `${at.getFullYear()}-${oraclePad(at.getMonth() + 1)}-${oraclePad(at.getDate())}`;
}

function oracleExactMoment(ts: number): string {
  const at = new Date(ts);
  return (
    `${oracleIsoDate(ts)} ${oraclePad(at.getHours())}:${oraclePad(at.getMinutes())}:${oraclePad(at.getSeconds())}` +
    ` (${at.toISOString()})`
  );
}

type OracleDayCoverage = {
  since_ms?: number | null;
  bounded?: boolean;
  scan_limit?: number | null;
};

function oracleCoverageClause(day: OracleDayCoverage): string {
  const parts: string[] = [];
  if (day.since_ms != null) parts.push(`since ${oracleClockTime(day.since_ms)}`);
  if (day.bounded) {
    parts.push(day.scan_limit != null ? `first ${oracleGrouped(day.scan_limit)} lines` : "line bound hit");
  }
  return parts.length === 0 ? "" : ` · ${parts.join(" · ")}`;
}

function oracleCallsLine(
  day:
    | ({ client_calls: number; failed: number } & OracleDayCoverage)
    | null
    | undefined
): string | null {
  if (!day) return null;
  const calls = `${day.client_calls} ${
    day.client_calls === 1 ? "client call" : "client calls"
  }`;
  return (day.failed > 0 ? `${calls} · ${day.failed} failed` : calls) + oracleCoverageClause(day);
}

function oracleMessage(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause);
}

function oracleSeenAgo(atMs: number, nowMs = Date.now()): string {
  const elapsed = Math.max(0, nowMs - atMs);
  const seconds = Math.round(elapsed / 1_000);
  if (seconds < 60) return `${seconds}s ago`;
  const minutes = Math.round(elapsed / 60_000);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  if (hours < 24) {
    return rest === 0 ? `${hours}h ago` : `${hours}h ${String(rest).padStart(2, "0")}m ago`;
  }
  const days = Math.floor(hours / 24);
  return `${days}d ${hours % 24}h ago`;
}

function oracleLastHeardMs(device: {
  last_frame_ms?: number | null;
  last_left_ms?: number | null;
  last_seen_ms?: number | null;
}): number | null {
  return device.last_frame_ms ?? device.last_left_ms ?? device.last_seen_ms ?? null;
}

function oraclePresenceText(
  device: {
    online: boolean;
    last_frame_ms?: number | null;
    last_left_ms?: number | null;
    last_seen_ms?: number | null;
  },
  nowMs = Date.now()
): string {
  const heard = oracleLastHeardMs(device);
  const word = device.online ? "online" : "offline";
  if (heard === null) return word;
  return `${word} · ${device.online ? "seen" : "last seen"} ${oracleSeenAgo(heard, nowMs)}`;
}

function oracleShortDeviceName(name: string, fleetNames: readonly string[]): string {
  const names = fleetNames.filter((entry) => entry !== "");
  if (names.length < 2 || name === "") return name;
  let prefix = names[0];
  for (const other of names.slice(1)) {
    let index = 0;
    while (index < prefix.length && index < other.length && prefix[index] === other[index]) {
      index += 1;
    }
    prefix = prefix.slice(0, index);
    if (prefix === "") return name;
  }
  const separator = prefix.length > 0 && !/[\p{L}\p{N}]$/u.test(prefix);
  if (!separator || !name.startsWith(prefix) || name.length <= prefix.length) return name;
  return name.slice(prefix.length);
}

function oracleDurationAge(ms: number): string {
  const seconds = Math.max(0, Math.round(ms / 1000));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ${String(seconds % 60).padStart(2, "0")}s`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ${String(minutes % 60).padStart(2, "0")}m`;
  const days = Math.floor(hours / 24);
  return `${days}d ${hours % 24}h`;
}

function oracleCompactAge(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h`;
  return `${Math.floor(hours / 24)}d`;
}

function oracleSpanText(spanMs: number): string {
  const total = Math.round(spanMs / 1000);
  if (total < 60) return `${total}s`;
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  if (minutes < 60) return seconds === 0 ? `${minutes}m` : `${minutes}m ${seconds}s`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest === 0 ? `${hours}h` : `${hours}h ${rest}m`;
}

// ── grouped ──────────────────────────────────────────────────────────────────────────────────

describe("grouped dual-run", () => {
  it("agrees with String(n) + the comma regex over integers, fractions and extremes", () => {
    const cases = [
      0, -0, 1, 12, 999, 1000, 1234, 50_000, 1_234_567, 1_000_000_000, 123_456_789,
      9_007_199_254_740_991, 1234567890123456, -1, -1000, -1234, 1234.5, 1234567.89,
      0.5, 999.999, 12.3456, 0.000001, 0.00001, 1e20, 1e21, 1.5e21, 1e-7, 1.5e-7,
      5e-324, Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY,
    ];
    for (const input of cases) {
      expect(grouped(input), `grouped(${input})`).toBe(oracleGrouped(input));
    }
  });
});

// ── Clocks and dates (local components from the same Date the oracle reads) ─────────────────

describe("clocks and dates dual-run", () => {
  const instants: Array<[string, number]> = [
    ["the measured token-sheet moment", new Date(2026, 10, 4, 9, 41, 5).getTime()],
    ["single-digit fields", new Date(2026, 0, 5, 7, 3, 2).getTime()],
    ["midnight", new Date(2026, 0, 1, 0, 0, 0).getTime()],
    ["end of day with milliseconds", new Date(2026, 10, 7, 23, 59, 59, 999).getTime()],
    ["the update-card pair, first", new Date(2026, 10, 7, 20, 55, 43).getTime()],
    ["the update-card pair, second", new Date(2026, 10, 7, 20, 55, 49).getTime()],
    ["epoch", 0],
    ["before the epoch", new Date(1960, 5, 15, 12, 30, 30).getTime()],
    ["fractional milliseconds truncate", new Date(2026, 10, 4, 9, 41, 5).getTime() + 0.9],
    ["last four-digit year", new Date(9999, 11, 31, 23, 59, 59).getTime()],
  ];
  // Expanded/odd years JS spells without the four-digit rule in isoDate but with it
  // (inverted) in toISOString: build them with setFullYear so 0..99 mean themselves.
  const oddYear = (year: number): number => {
    const at = new Date(2026, 6, 15, 12, 0, 0, 7);
    at.setFullYear(year);
    return at.getTime();
  };
  instants.push(
    ["year 999", oddYear(999)],
    ["year 5", oddYear(5)],
    ["year 0", oddYear(0)],
    ["year -1", oddYear(-1)],
    ["year 10000", oddYear(10000)]
  );

  it("clockTime agrees", () => {
    for (const [label, ts] of instants) {
      expect(clockTime(ts), label).toBe(oracleClockTime(ts));
    }
    expect(clockTime(Number.NaN)).toBe(oracleClockTime(Number.NaN));
  });

  it("clockTimeSeconds agrees", () => {
    for (const [label, ts] of instants) {
      expect(clockTimeSeconds(ts), label).toBe(oracleClockTimeSeconds(ts));
    }
    expect(clockTimeSeconds(Number.NaN)).toBe(oracleClockTimeSeconds(Number.NaN));
  });

  it("isoDate agrees", () => {
    for (const [label, ts] of instants) {
      expect(isoDate(ts), label).toBe(oracleIsoDate(ts));
    }
    expect(isoDate(Number.NaN)).toBe(oracleIsoDate(Number.NaN));
  });

  it("exactMoment agrees, expanded years included", () => {
    for (const [label, ts] of instants) {
      expect(exactMoment(ts), label).toBe(oracleExactMoment(ts));
    }
  });

  it("exactMoment throws RangeError on an invalid time, as toISOString did", () => {
    expect(() => oracleExactMoment(Number.NaN)).toThrow(RangeError);
    expect(() => exactMoment(Number.NaN)).toThrow(RangeError);
    expect(() => exactMoment(8_640_000_000_000_001)).toThrow(RangeError);
  });
});

// ── Coverage and calls clauses ───────────────────────────────────────────────────────────────

describe("coverageClause and callsLine dual-run", () => {
  const since = new Date(2026, 10, 4, 9, 41, 5).getTime();
  const coverageCases: DayCoverage[] = [
    {},
    { since_ms: null },
    { since_ms: undefined },
    { since_ms: since },
    { since_ms: 0 },
    { since_ms: Number.NaN },
    { bounded: true },
    { bounded: true, scan_limit: 50_000 },
    { bounded: true, scan_limit: 1000 },
    { bounded: true, scan_limit: Number.NaN },
    { bounded: false, scan_limit: 50_000 },
    { since_ms: since, bounded: true, scan_limit: 1000 },
    { since_ms: since, bounded: true },
    { since_ms: since, bounded: false, scan_limit: 1000 },
  ];

  it("coverageClause agrees case for case", () => {
    for (const day of coverageCases) {
      expect(coverageClause(day), JSON.stringify(day)).toBe(oracleCoverageClause(day));
    }
  });

  it("callsLine agrees, absent day included", () => {
    const days = [
      null,
      undefined,
      { client_calls: 141, failed: 4 },
      { client_calls: 1, failed: 0 },
      { client_calls: 1, failed: 1 },
      { client_calls: 0, failed: 0 },
      { client_calls: 2, failed: 0, since_ms: since },
      { client_calls: 3, failed: 2, bounded: true },
      { client_calls: 3, failed: 2, bounded: true, scan_limit: 50_000 },
      { client_calls: 3, failed: 2, since_ms: since, bounded: true, scan_limit: 1000 },
    ] as const;
    for (const day of days) {
      expect(callsLine(day), JSON.stringify(day)).toBe(oracleCallsLine(day));
    }
  });

  it("message (the shell-kept helper) is unchanged", () => {
    const causes: unknown[] = [
      new Error("x"),
      new TypeError("bad type"),
      "x",
      42,
      0,
      null,
      undefined,
      { message: "not an Error" },
      ["a", "b"],
    ];
    for (const cause of causes) {
      expect(message(cause), String(cause)).toBe(oracleMessage(cause));
    }
  });
});

// ── seenAgo / lastHeardMs / presenceText ─────────────────────────────────────────────────────

describe("seenAgo dual-run", () => {
  const NOW = new Date(2026, 10, 5, 12, 0, 0).getTime();

  it("agrees across every unit boundary the rounding crosses", () => {
    const elapsed = [
      0, 1, 499, 500, 501, 1499, 1500, 15_000, 59_499, 59_500, 59_999, 60_000, 61_000,
      7 * 60_000, 89_500, 59 * 60_000, 60 * 60_000, (60 + 49) * 60_000, 89 * 60_000,
      90 * 60_000, 3_600_000, 3 * 3_600_000, 23 * 3_600_000 + 59 * 60_000, 86_400_000,
      29 * 3_600_000, 49 * 3_600_000, 365 * 86_400_000,
    ];
    for (const ms of elapsed) {
      expect(seenAgo(NOW - ms, NOW), `elapsed=${ms}`).toBe(oracleSeenAgo(NOW - ms, NOW));
    }
  });

  it("agrees on a backwards clock and on non-finite inputs", () => {
    const pairs: Array<[number, number]> = [
      [NOW + 5_000, NOW],
      [Number.NaN, NOW],
      [NOW, Number.NaN],
      [NOW - Number.POSITIVE_INFINITY, NOW],
      [NOW, Number.POSITIVE_INFINITY],
      [Number.POSITIVE_INFINITY, NOW],
      [Number.NEGATIVE_INFINITY, NOW],
    ];
    for (const [at, now] of pairs) {
      expect(seenAgo(at, now), `at=${at} now=${now}`).toBe(oracleSeenAgo(at, now));
    }
  });
});

describe("lastHeardMs and presenceText dual-run", () => {
  const NOW = new Date(2026, 10, 5, 12, 0, 0).getTime();

  it("lastHeardMs reads frame, then left, then seen — zero is a moment", () => {
    const devices = [
      { last_frame_ms: 300, last_left_ms: 200, last_seen_ms: 100 },
      { last_frame_ms: null, last_left_ms: 200, last_seen_ms: 100 },
      { last_frame_ms: null, last_left_ms: null, last_seen_ms: 100 },
      { last_frame_ms: null, last_left_ms: null, last_seen_ms: null },
      {},
      { last_frame_ms: 0, last_left_ms: 200, last_seen_ms: 100 },
      { last_frame_ms: undefined, last_left_ms: 0, last_seen_ms: 100 },
      { last_seen_ms: 0 },
    ];
    for (const device of devices) {
      expect(lastHeardMs(device), JSON.stringify(device)).toBe(oracleLastHeardMs(device));
    }
  });

  it("presenceText agrees for online, offline, source precedence and no evidence", () => {
    const devices = [
      { online: true, last_frame_ms: NOW - 15_000 },
      { online: false, last_frame_ms: NOW - (2 * 24 + 5) * 3_600_000 },
      { online: true, last_frame_ms: null },
      { online: false },
      { online: false, last_frame_ms: null, last_left_ms: NOW - 7 * 60_000, last_seen_ms: NOW - 3 * 3_600_000 },
      { online: true, last_frame_ms: NOW + 60_000 },
      { online: false, last_seen_ms: 0 },
      { online: true, last_frame_ms: Number.NaN },
    ];
    for (const device of devices) {
      expect(presenceText(device, NOW), JSON.stringify(device)).toBe(oraclePresenceText(device, NOW));
    }
  });
});

// ── shortDeviceName ──────────────────────────────────────────────────────────────────────────

describe("shortDeviceName dual-run", () => {
  const desktops = ["DESKTOP-9VH92BJ", "DESKTOP-14RJCR8", "DESKTOP-CPH4KB2"];

  it("agrees over the fleet, inside-word prefixes, and the empty edges", () => {
    const cases: Array<[string, readonly string[]]> = [
      ["DESKTOP-9VH92BJ", desktops],
      ["DESKTOP-14RJCR8", desktops],
      ["DESKTOP-CPH4KB2", desktops],
      ["DESKTOP-Z", desktops],
      ["workshop", ["workshop", "attic", "studio"]],
      ["alpha1", ["alpha1", "alpha2"]],
      ["alpha2", ["alpha1", "alpha2"]],
      ["DESKTOP-9VH92BJ", ["DESKTOP-9VH92BJ"]],
      ["DESKTOP-9VH92BJ", []],
      ["", desktops],
      ["DESKTOP-9VH92BJ", ["", "DESKTOP-9VH92BJ", "", "DESKTOP-CPH4KB2"]],
      ["DESKTOP-", ["DESKTOP-", "DESKTOP-X"]],
      ["DESKTOP-A", ["DESKTOP-A", "DESKTOP-A"]],
      ["other", ["DESKTOP-A", "DESKTOP-B"]],
      ["node_1", ["node_1", "node_2"]],
      ["abc1x", ["abc1x", "abc12"]],
      ["café-1", ["café-1", "café-2"]],
      ["日本-1", ["日本-1", "日本-2"]],
      ["日本語1", ["日本語1", "日本語2"]],
      ["a😀-1", ["a😀-1", "a😀-2"]],
      ["e\u0301-1", ["e\u0301-1", "e\u0301-2"]],
    ];
    for (const [name, fleet] of cases) {
      expect(shortDeviceName(name, fleet), `${name} / ${fleet.join(",")}`).toBe(
        oracleShortDeviceName(name, fleet)
      );
    }
  });
});

// ── age.ts durations ─────────────────────────────────────────────────────────────────────────

describe("age.ts durations dual-run", () => {
  it("age agrees across its rounding boundaries and non-finite inputs", () => {
    const cases = [
      0, 1, 499, 500, 501, 42_000, 59_499, 59_500, 59_999, 60_000, 185_000, 3_599_499,
      3_599_999, 7_800_000, 86_399_999, 86_400_000, 273_600_000, 365 * 86_400_000,
      -1, -1500, -5000, Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY,
    ];
    for (const ms of cases) {
      expect(candidateDurationAge(ms), `age(${ms})`).toBe(oracleDurationAge(ms));
    }
  });

  it("compactAge agrees across its floored boundaries and non-finite inputs", () => {
    const cases = [
      0, 999, 12_000, 59_999, 60_000, 61_000, 5 * 60_000, 59 * 60_000 + 59_000,
      2 * 3_600_000, 23 * 3_600_000 + 59 * 60_000, 24 * 3_600_000, 3 * 86_400_000,
      -1, -5000, Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY,
    ];
    for (const ms of cases) {
      expect(compactAge(ms), `compactAge(${ms})`).toBe(oracleCompactAge(ms));
    }
  });

  it("spanText agrees, zero-remainder drops and negative spans included", () => {
    const cases = [
      0, 499, 500, 45_000, 59_499, 59_500, 59_600, 59_999, 60_000, 90_000, 130_000,
      65 * 60_000, 17 * 3_600_000, 25 * 3_600_000, 26.5 * 3_600_000, 86_400_000,
      -500, -597, -1500, -45_000, -90_000, Number.NaN, Number.POSITIVE_INFINITY,
      Number.NEGATIVE_INFINITY,
    ];
    for (const ms of cases) {
      expect(spanText(ms), `spanText(${ms})`).toBe(oracleSpanText(ms));
    }
  });
});
