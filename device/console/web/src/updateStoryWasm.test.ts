// Dual-run equivalence for the updateStory.ts migration to Rust/wasm.
//
// The oracle below is the pre-migration TypeScript pure logic, copied verbatim
// (startedStory / startMoment / insideStart / updateClause / updateChannel / namedChannel /
// processStartMs) at the migration commit. The candidate is the same inputs through the
// wasm-backed exports of updateStory.ts. Same input must give same output over the existing cases
// and the boundaries between them: the start sentence with and without a journal moment, the one
// version per surface, the updater's answer that belongs to this start and the one that predates
// it, the apply that IS the start, the update card's silence, the unknown outcome, the channel the
// journal names over the launcher's, and the process start the journal's newest entry gives.
// The oracle's own time spellings (seenAgo / exactMoment) are the wasm-backed helpers format.ts
// already exports; they are not the module under test.
// The Rust unit tests in device/console-logic run the identical tables natively.
import { describe, expect, it } from "vitest";
import type { DeviceUpdate, HostFacts } from "./api";
import { exactMoment, seenAgo } from "./format";
import {
  processStartMs,
  startedLine,
  startedStory,
  updateChannel,
  type StartStoryContext
} from "./updateStory";

// ── Oracle: the pre-migration pure logic, verbatim ──────────────────────────────────────────

function oracleStartedStory(
  update: DeviceUpdate | null | undefined,
  context: StartStoryContext = {}
): { text: string; title: string | null } | null {
  const detail = update?.verdict?.detail?.trim();
  if (!detail) return null;
  const last = update?.last_update ?? null;
  if (!detail.startsWith("started ")) {
    const updatedTo = /^updated to\s+(\S+)/.exec(detail)?.[1] ?? null;
    if (updatedTo !== null && updatedTo === context.shownVersion) {
      if (context.updateShown) return null;
      return last && oracleInsideStart(last.at_ms, context)
        ? { text: `updated ${seenAgo(last.at_ms, context.nowMs)}`, title: null }
        : null;
    }
    return { text: detail, title: null };
  }
  const startVersion = detail.slice("started ".length).trim();
  const startedAt = oracleStartMoment(context.startedAtMs);
  const clause = context.updateShown
    ? null
    : oracleUpdateClause(last, update?.rolled_back_to, context);
  const repeatsSurface = startVersion === "" || startVersion === (context.shownVersion ?? null);
  let base: string | null;
  if (startedAt !== null) {
    const age = seenAgo(startedAt, context.nowMs);
    base = repeatsSurface
      ? context.versionElsewhere === true
        ? age
        : `started ${age}`
      : `started ${startVersion} · ${age}`;
  } else {
    base =
      startVersion !== "" && startVersion !== (context.shownVersion ?? null) ? detail : null;
  }
  const text = base ? (clause ? `${base} (${clause})` : base) : clause;
  if (!text) return null;
  return { text, title: startedAt !== null ? exactMoment(startedAt) : null };
}

function oracleStartMoment(at: number | null | undefined): number | null {
  return typeof at === "number" && Number.isFinite(at) && at > 0 ? at : null;
}

function oracleInsideStart(atMs: number, context: StartStoryContext): boolean {
  const startedAt = oracleStartMoment(context.startedAtMs);
  return startedAt !== null && atMs >= startedAt;
}

function oracleUpdateClause(
  last: NonNullable<DeviceUpdate["last_update"]> | null,
  rolledBackTo: string | undefined,
  context: StartStoryContext
): string | null {
  if (!last || !oracleInsideStart(last.at_ms, context)) return null;
  switch (last.outcome) {
    case "refused":
      return last.to ? `update to ${last.to} refused` : "update refused";
    case "applied":
      if (last.at_ms === oracleStartMoment(context.startedAtMs)) return null;
      return `updated ${seenAgo(last.at_ms, context.nowMs)}`;
    case "rolled_back":
      if (last.to) {
        return rolledBackTo
          ? `update to ${last.to} rolled back to ${rolledBackTo}`
          : `update to ${last.to} rolled back`;
      }
      return rolledBackTo ? `rolled back to ${rolledBackTo}` : "rolled back";
    default:
      return null;
  }
}

function oracleNamedChannel(value: unknown): string | null {
  return typeof value === "string" && value.trim() !== "" ? value.trim() : null;
}

function oracleUpdateChannel(device: {
  host?: Pick<HostFacts, "restarts" | "update"> | null;
}): string | null {
  return (
    oracleNamedChannel(device.host?.restarts?.[0]?.channel) ??
    oracleNamedChannel(device.host?.update?.current?.channel)
  );
}

function oracleProcessStartMs(device: {
  host?: { restarts?: { at_ms?: number }[] | null } | null;
}): number | null {
  return oracleStartMoment(device.host?.restarts?.[0]?.at_ms);
}

// ── Cases: the existing suite's tables and the boundaries between them ─────────────────────

const HOUR = 3_600_000;
const NOW = 1_800_000_000_000;
const START = NOW - 2 * HOUR;
const context: StartStoryContext = { startedAtMs: START, shownVersion: "0.3.277", nowMs: NOW };

const storyCases: Array<[string, DeviceUpdate | null | undefined, StartStoryContext]> = [
  ["no update", null, context],
  ["an update without a verdict", {}, context],
  ["a blank detail", { verdict: { outcome: "ok", detail: "  " } }, context],
  [
    "a fresh start of the version the surface shows",
    { verdict: { outcome: "ok", detail: "started 0.3.286" } },
    { startedAtMs: NOW - 24 * 60_000, shownVersion: "0.3.286", nowMs: NOW }
  ],
  [
    "an answer that predates the start",
    {
      verdict: { outcome: "ok", detail: "started 0.3.277" },
      last_update: { to: "0.3.273", outcome: "applied", at_ms: START - 30 * 60_000 }
    },
    context
  ],
  [
    "an answer inside the start",
    {
      verdict: { outcome: "ok", detail: "started 0.3.277" },
      last_update: { to: "0.3.277", outcome: "applied", at_ms: NOW - 12 * 60_000 }
    },
    context
  ],
  [
    "the apply that is the start",
    {
      verdict: { outcome: "ok", detail: "started 0.3.277" },
      last_update: { to: "0.3.277", outcome: "applied", at_ms: START }
    },
    context
  ],
  ["a version that repeats the chip", { verdict: { outcome: "ok", detail: "started 0.3.277" } }, context],
  [
    "no version to repeat",
    { verdict: { outcome: "ok", detail: "started 0.3.277" } },
    { ...context, shownVersion: null }
  ],
  [
    "a start naming another version",
    { verdict: { outcome: "ok", detail: "started 0.3.275" } },
    { ...context, shownVersion: "0.3.42" }
  ],
  [
    "a differing version with no journal moment",
    { verdict: { outcome: "ok", detail: "started 0.3.275" } },
    { ...context, startedAtMs: null, shownVersion: "0.3.42" }
  ],
  [
    "an applied answer with no journal moment",
    {
      verdict: { outcome: "ok", detail: "started 0.3.277" },
      last_update: { to: "0.3.277", outcome: "applied", at_ms: NOW - 12 * 60_000 }
    },
    { ...context, startedAtMs: null }
  ],
  [
    "a refusal the device is making now",
    {
      verdict: { outcome: "needs_attention", detail: "refused: nothing was installed" },
      last_update: { to: "0.3.278", outcome: "refused", at_ms: NOW - 2 * 60_000 }
    },
    context
  ],
  [
    "a refusal that predates the start",
    {
      verdict: { outcome: "ok", detail: "started 0.3.277" },
      last_update: { to: "0.3.278", outcome: "refused", at_ms: START - 1 }
    },
    context
  ],
  [
    "a refusal inside the start",
    {
      verdict: { outcome: "ok", detail: "started 0.3.277" },
      last_update: { to: "0.3.278", outcome: "refused", at_ms: START + HOUR }
    },
    context
  ],
  [
    "a rollback inside the start",
    {
      verdict: { outcome: "ok", detail: "started 0.3.277" },
      last_update: { to: "0.3.278", outcome: "rolled_back", at_ms: START + HOUR },
      rolled_back_to: "0.3.277"
    },
    context
  ],
  [
    "a rollback without a target",
    {
      verdict: { outcome: "ok", detail: "started 0.3.277" },
      last_update: { to: "0.3.278", outcome: "rolled_back", at_ms: START + HOUR }
    },
    context
  ],
  [
    "an applied verdict aged",
    {
      verdict: { outcome: "ok", detail: "updated to 0.3.277" },
      last_update: { to: "0.3.277", outcome: "applied", at_ms: NOW - 12 * 60_000 }
    },
    context
  ],
  [
    "an applied verdict beside the update card",
    {
      verdict: { outcome: "ok", detail: "updated to 0.3.277" },
      last_update: { to: "0.3.277", outcome: "applied", at_ms: NOW - 12 * 60_000 }
    },
    { ...context, updateShown: true }
  ],
  [
    "the card drops the update clause",
    {
      verdict: { outcome: "ok", detail: "started 0.3.277" },
      last_update: { to: "0.3.277", outcome: "applied", at_ms: NOW - 12 * 60_000 }
    },
    { ...context, updateShown: true }
  ],
  ["a surface whose column states the version", { verdict: { outcome: "ok", detail: "started 0.3.277" } }, { ...context, versionElsewhere: true }],
  [
    "that surface keeps the update's age",
    {
      verdict: { outcome: "ok", detail: "started 0.3.277" },
      last_update: { to: "0.3.277", outcome: "applied", at_ms: NOW - 12 * 60_000 }
    },
    { ...context, versionElsewhere: true }
  ],
  [
    "an outcome the console does not know",
    {
      verdict: { outcome: "ok", detail: "started 0.3.277" },
      last_update: { to: "0.3.278", outcome: "superseded", at_ms: START + HOUR }
    },
    context
  ],
  [
    "an applied sentence with odd whitespace",
    {
      verdict: { outcome: "ok", detail: "updated to \t 0.3.277" },
      last_update: { to: "0.3.277", outcome: "applied", at_ms: NOW - 12 * 60_000 }
    },
    context
  ],
  ["an applied sentence with no version", { verdict: { outcome: "ok", detail: "updated to " } }, context]
];

describe("startedStory matches the pre-migration logic", () => {
  for (const [name, update, given] of storyCases) {
    it(name, () => {
      expect(startedStory(update, given)).toEqual(oracleStartedStory(update, given));
      expect(startedLine(update, given)).toBe(oracleStartedStory(update, given)?.text ?? null);
    });
  }
});

const channelCases: Array<{
  host?: Pick<HostFacts, "restarts" | "update"> | null;
}> = [
  {
    host: {
      restarts: [{ at_ms: START, version: "0.3.280", channel: "canary" }],
      update: { current: { version: "0.3.280", channel: "stable" } }
    }
  },
  {
    host: {
      restarts: [{ at_ms: START, version: "0.3.280" }],
      update: { current: { version: "0.3.280", channel: "beta" } }
    }
  },
  {},
  { host: null },
  { host: { restarts: [] } },
  {
    host: {
      restarts: [{ at_ms: START, channel: "   " }],
      update: { current: { channel: "" } }
    }
  }
];

describe("updateChannel matches the pre-migration logic", () => {
  for (const [index, device] of channelCases.entries()) {
    it(`case ${index}`, () => {
      expect(updateChannel(device)).toBe(oracleUpdateChannel(device));
    });
  }
});

const processCases: Array<{ host?: { restarts?: { at_ms?: number }[] | null } | null }> = [
  { host: { restarts: [{ at_ms: 5 }, { at_ms: 1 }] } },
  { host: { restarts: [] } },
  { host: null },
  {},
  { host: { restarts: [{ at_ms: 0 }] } }
];

describe("processStartMs matches the pre-migration logic", () => {
  for (const [index, device] of processCases.entries()) {
    it(`case ${index}`, () => {
      expect(processStartMs(device)).toBe(oracleProcessStartMs(device));
    });
  }
});
