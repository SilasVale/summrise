import { afterEach, describe, expect, it, vi } from "vitest";
import type { DeviceUpdate, HostFacts } from "./api";
import { exactMoment, seenAgo } from "./format";
import type { StartStory, StartStoryContext } from "./updateStory";
import { processStartMs, startedStory, updateChannel } from "./updateStory";

/**
 * Dual-run equivalence for the update story: the pre-migration updateStory.ts logic, copied
 * verbatim below as an oracle, against the wasm-backed candidate in `updateStory.ts`, over the
 * same tables. The formatting helpers the oracle calls (`seenAgo`, `exactMoment`) are not part of
 * this migration; both sides read them from the same module.
 */

// ── Oracle: the pre-migration updateStory.ts logic, verbatim ────────────────────────────────

function startedStoryO(
  update: DeviceUpdate | null | undefined,
  context: StartStoryContext = {}
): StartStory | null {
  const detail = update?.verdict?.detail?.trim();
  if (!detail) return null;
  const last = update?.last_update ?? null;

  if (!detail.startsWith("started ")) {
    const updatedTo = /^updated to\s+(\S+)/.exec(detail)?.[1] ?? null;
    if (updatedTo !== null && updatedTo === context.shownVersion) {
      if (context.updateShown) return null;
      return last && insideStart(last.at_ms, context)
        ? { text: `updated ${seenAgo(last.at_ms, context.nowMs)}`, title: null }
        : null;
    }
    return { text: detail, title: null };
  }

  const startVersion = detail.slice("started ".length).trim();
  const startedAt = startMoment(context.startedAtMs);
  const clause = context.updateShown
    ? null
    : updateClause(last, update?.rolled_back_to, context);
  const repeatsSurface =
    startVersion === "" || startVersion === (context.shownVersion ?? null);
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

function updateChannelO(device: {
  host?: Pick<HostFacts, "restarts" | "update"> | null;
}): string | null {
  return (
    namedChannel(device.host?.restarts?.[0]?.channel) ??
    namedChannel(device.host?.update?.current?.channel)
  );
}

function namedChannel(value: unknown): string | null {
  return typeof value === "string" && value.trim() !== "" ? value.trim() : null;
}

function processStartMsO(device: {
  host?: { restarts?: { at_ms?: number }[] | null } | null;
}): number | null {
  return startMoment(device.host?.restarts?.[0]?.at_ms);
}

function startMoment(at: number | null | undefined): number | null {
  return typeof at === "number" && Number.isFinite(at) && at > 0 ? at : null;
}

function insideStart(atMs: number, context: StartStoryContext): boolean {
  const startedAt = startMoment(context.startedAtMs);
  return startedAt !== null && atMs >= startedAt;
}

function updateClause(
  last: NonNullable<DeviceUpdate["last_update"]> | null,
  rolledBackTo: string | undefined,
  context: StartStoryContext
): string | null {
  if (!last || !insideStart(last.at_ms, context)) return null;
  switch (last.outcome) {
    case "refused":
      return last.to ? `update to ${last.to} refused` : "update refused";
    case "applied":
      if (last.at_ms === startMoment(context.startedAtMs)) return null;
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

// ── The tables ─────────────────────────────────────────────────────────────────────────────

const NOW = 1_700_000_000_000;
const START = NOW - 2 * 60 * 60_000;

const UPDATES: (DeviceUpdate | null | undefined)[] = [
  null,
  undefined,
  {},
  { verdict: null },
  { verdict: { outcome: "started", detail: "   " } },
  { verdict: { outcome: "started", detail: "started 0.3.275" } },
  { verdict: { outcome: "started", detail: "started 0.3.276" } },
  { verdict: { outcome: "started", detail: "started " } },
  { verdict: { outcome: "started", detail: "started 0.3.275  " } },
  { verdict: { outcome: "started", detail: "refused: nothing was installed" } },
  {
    verdict: { outcome: "started", detail: "updated to 0.3.276" },
    last_update: { outcome: "applied", at_ms: START + 60_000 }
  },
  { verdict: { outcome: "started", detail: "updated to 0.3.276" }, last_update: null },
  {
    verdict: { outcome: "started", detail: "updated to 0.3.276" },
    last_update: { outcome: "applied", at_ms: START - 60_000 }
  },
  {
    verdict: { outcome: "started", detail: "started 0.3.275" },
    last_update: { outcome: "refused", to: "0.3.276", at_ms: START + 30_000 }
  },
  {
    verdict: { outcome: "started", detail: "started 0.3.275" },
    last_update: { outcome: "refused", at_ms: START + 30_000 }
  },
  {
    verdict: { outcome: "started", detail: "started 0.3.275" },
    last_update: { outcome: "applied", at_ms: START }
  },
  {
    verdict: { outcome: "started", detail: "started 0.3.275" },
    last_update: { outcome: "applied", at_ms: START + 45_000 }
  },
  {
    verdict: { outcome: "started", detail: "started 0.3.275" },
    last_update: { outcome: "rolled_back", to: "0.3.276", at_ms: START + 45_000 },
    rolled_back_to: "0.3.275"
  },
  {
    verdict: { outcome: "started", detail: "started 0.3.275" },
    last_update: { outcome: "rolled_back", at_ms: START + 45_000 }
  },
  {
    verdict: { outcome: "started", detail: "started 0.3.275" },
    last_update: { outcome: "rolled_back", at_ms: START + 45_000 },
    rolled_back_to: "0.3.275"
  },
  {
    verdict: { outcome: "started", detail: "started 0.3.275" },
    last_update: { outcome: "failed", at_ms: START + 45_000 }
  },
  {
    verdict: { outcome: "started", detail: "started 0.3.275" },
    last_update: { outcome: "applied", at_ms: START - 1 }
  }
];

const CONTEXTS: StartStoryContext[] = [
  { nowMs: NOW },
  { nowMs: NOW, startedAtMs: null },
  { nowMs: NOW, startedAtMs: START, shownVersion: "0.3.275" },
  { nowMs: NOW, startedAtMs: START, shownVersion: "0.3.275", versionElsewhere: true },
  { nowMs: NOW, startedAtMs: START, shownVersion: "0.3.276" },
  { nowMs: NOW, startedAtMs: START, shownVersion: null },
  { nowMs: NOW, startedAtMs: START, updateShown: true },
  { nowMs: NOW, startedAtMs: START + 60_000 },
  { nowMs: NOW, startedAtMs: 0 }
];

const CHANNEL_DEVICES: { host?: Pick<HostFacts, "restarts" | "update"> | null }[] = [
  {},
  { host: null },
  { host: {} },
  { host: { restarts: [], update: { current: { channel: "stable" } } } },
  {
    host: {
      restarts: [{ at_ms: 1, channel: "canary" }],
      update: { current: { channel: "stable" } }
    }
  },
  {
    host: {
      restarts: [{ at_ms: 1, channel: "  " }],
      update: { current: { channel: " stable " } }
    }
  },
  {
    host: { restarts: [{ at_ms: 1, channel: "" }], update: { current: { channel: "" } } }
  },
  { host: { restarts: [{ at_ms: 1 }], update: null } }
];

const START_DEVICES: { host?: { restarts?: { at_ms?: number }[] | null } | null }[] = [
  {},
  { host: null },
  { host: {} },
  { host: { restarts: [] } },
  { host: { restarts: [{}] } },
  { host: { restarts: [{ at_ms: 0 }] } },
  { host: { restarts: [{ at_ms: -5 }] } },
  { host: { restarts: [{ at_ms: 1234.5 }, { at_ms: 99 }] } }
];

afterEach(() => {
  vi.useRealTimers();
});

describe("updateStory wasm dual-run", () => {
  it("startedStory matches the oracle over every update × context", () => {
    for (const update of UPDATES) {
      for (const context of CONTEXTS) {
        expect(startedStory(update, context)).toEqual(startedStoryO(update, context));
      }
    }
  });

  it("the default clock is read the same way", () => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW);
    for (const update of UPDATES) {
      expect(startedStory(update)).toEqual(startedStoryO(update));
    }
  });

  it("updateChannel matches the oracle", () => {
    for (const device of CHANNEL_DEVICES) {
      expect(updateChannel(device)).toEqual(updateChannelO(device));
    }
  });

  it("processStartMs matches the oracle", () => {
    for (const device of START_DEVICES) {
      expect(processStartMs(device)).toEqual(processStartMsO(device));
    }
  });
});
