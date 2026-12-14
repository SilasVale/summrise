import { afterEach, describe, expect, it, vi } from "vitest";
import type { UpdatePageDevice, UpdateRow } from "./updateCard";
import { updateRows } from "./updateCard";
import { clockTimeSeconds, exactMoment, isoDate } from "./format";
import { processStartMs, startedLine, updateChannel } from "./updateStory";
import { versionEqual, versionRelation, type Release } from "./versions";

/**
 * Dual-run equivalence for the Machine tab's update card: the pre-migration updateCard.ts logic,
 * copied verbatim below as an oracle, against the wasm-backed candidate in `updateCard.ts`, over
 * the same device × release tables. The oracle calls the same dependencies the old module called
 * (`versions.ts`, `format.ts`, `updateStory.ts`), so the Rust copies of their rules are pinned
 * against the originals too.
 */

// ── Oracle: the pre-migration updateCard.ts logic, verbatim ────────────────────────────────

type ReleaseTarget = Pick<Release, "version" | "from">;

function versionTextO(running: string, target: ReleaseTarget | null | undefined): string {
  if (target === undefined) return running;
  if (target === null) return `${running} · release unknown`;
  const relation = versionRelation(running, target.version);
  const whose = target.from === "installer" ? "the release" : "the fleet's";
  const current =
    target.from === "installer" ? "current (the release)" : "current (the newest build in the fleet)";
  if (relation === "current") return `${running} · ${current}`;
  if (relation === "behind") return `${running} · behind ${whose} ${target.version}`;
  if (relation === "ahead") return `${running} · ahead of ${whose} ${target.version}`;
  return `${running} · release ${target.version}`;
}

function momentRowO(key: string, label: string, atMs: number | null | undefined): UpdateRow {
  if (typeof atMs === "number" && Number.isFinite(atMs) && atMs > 0) {
    return {
      key,
      label,
      text: `${isoDate(atMs)} ${clockTimeSeconds(atMs)}`,
      exact: exactMoment(atMs)
    };
  }
  return { key, label, text: "not recorded", absent: true };
}

function checkRowO(
  checkAtMs: number | null | undefined,
  resultAtMs: number | null | undefined
): UpdateRow {
  const row = momentRowO("check", "Last check", checkAtMs);
  if (!row.absent) return row;
  if (typeof resultAtMs === "number" && Number.isFinite(resultAtMs) && resultAtMs > 0) {
    return {
      key: "check",
      label: "Last check",
      text: "not recorded before this update",
      absent: true
    };
  }
  return row;
}

function outcomeWordO(outcome: string): string {
  return outcome === "rolled_back" ? "rolled back" : outcome;
}

function trimmedO(value: string | null | undefined): string | null {
  return typeof value === "string" && value.trim() !== "" ? value.trim() : null;
}

function updateRowsO(
  device: UpdatePageDevice,
  nowMs = Date.now(),
  release: ReleaseTarget | null | undefined = undefined
): UpdateRow[] {
  const update = device.update ?? null;
  const last = update?.last_update ?? null;
  const verdict = update?.verdict ?? null;
  const detail = verdict?.detail?.trim() ?? "";
  const running = trimmedO(update?.current);
  const target = trimmedO(last?.to);
  const applied = last?.outcome === "applied" ? target : null;
  const startedAtMs = processStartMs(device);
  const rolledBack = last?.outcome === "rolled_back" ? trimmedO(update?.rolled_back_to) : null;
  const beforeStart =
    startedAtMs !== null &&
    last !== null &&
    Number.isFinite(last.at_ms) &&
    last.at_ms < startedAtMs;
  const rows: UpdateRow[] = [];

  if (last) {
    const appliedRow = applied !== null && running !== null && versionEqual(applied, running);
    if (appliedRow) {
      rows.push({ key: "applied", label: "Applied", text: versionTextO(running, release) });
    } else {
      if (running !== null && !(rolledBack !== null && versionEqual(running, rolledBack))) {
        rows.push({ key: "running", label: "Running", text: versionTextO(running, release) });
      }
      if (target !== null) rows.push({ key: "target", label: "Last target", text: target });
    }
    if (!(appliedRow && last.outcome === "applied" && !beforeStart)) {
      rows.push({
        key: "outcome",
        label: "Last outcome",
        text: outcomeWordO(last.outcome) + (beforeStart ? " · before this start" : "")
      });
    }
    if (rolledBack !== null) {
      const rollbackIsRunning = running !== null && versionEqual(running, rolledBack);
      rows.push({
        key: "rolled_back_to",
        label: "Rolled back to",
        text: rollbackIsRunning ? versionTextO(rolledBack, release) : rolledBack
      });
    }
    rows.push(momentRowO("result", "Last result", last.at_ms));
  } else if (verdict !== null && detail !== "") {
    if (running !== null) {
      rows.push({ key: "running", label: "Running", text: versionTextO(running, release) });
    }
    rows.push({
      key: "verdict",
      label: "Result",
      text:
        `${verdict.outcome} · ` +
        (startedLine(update, { startedAtMs, shownVersion: device.version, nowMs }) ?? detail)
    });
  } else {
    if (running !== null) {
      rows.push({ key: "running", label: "Running", text: versionTextO(running, release) });
    }
    rows.push({ key: "target", label: "Last target", text: "not recorded", absent: true });
    rows.push({ key: "outcome", label: "Last outcome", text: "not recorded", absent: true });
    rows.push({ key: "result", label: "Last result", text: "not recorded", absent: true });
  }

  rows.push(checkRowO(update?.last_check?.at_ms, last?.at_ms));
  const channel = updateChannel(device);
  rows.push({
    key: "channel",
    label: "Channel",
    text: channel ?? "not reported",
    absent: channel === null
  });
  return rows;
}

// ── The tables ─────────────────────────────────────────────────────────────────────────────

const NOW = 1_700_000_000_000;
const START = NOW - 2 * 60 * 60_000;
const LAST_AT = NOW - 30 * 60_000;
const CHECK_AT = NOW - 10 * 60_000;

const DEVICES: UpdatePageDevice[] = [
  {},
  { version: "0.3.290", update: null },
  { version: "0.3.290", update: { current: "0.3.290" } },
  {
    version: "0.3.290",
    update: {
      current: "0.3.290",
      last_update: { outcome: "applied", to: "0.3.290", at_ms: START - 1000 },
      last_check: { at_ms: CHECK_AT }
    },
    host: { restarts: [{ at_ms: START }], update: { current: { channel: "canary" } } }
  },
  {
    version: "0.3.290",
    update: {
      current: "0.3.290",
      last_update: { outcome: "applied", to: "0.3.290", at_ms: LAST_AT }
    },
    host: { restarts: [{ at_ms: START }] }
  },
  {
    version: "0.3.280",
    update: {
      current: "0.3.280",
      last_update: { outcome: "applied", to: "0.3.290", at_ms: LAST_AT },
      last_check: { at_ms: CHECK_AT }
    },
    host: { restarts: [{ at_ms: START }], update: { current: { channel: " stable " } } }
  },
  {
    version: "0.3.280",
    update: {
      current: "0.3.280",
      rolled_back_to: "0.3.280",
      last_update: { outcome: "rolled_back", to: "0.3.291", at_ms: LAST_AT }
    },
    host: { restarts: [{ at_ms: START }] }
  },
  {
    version: "0.3.280",
    update: { current: "0.3.280", verdict: { outcome: "started", detail: "started 0.3.280" } },
    host: { restarts: [{ at_ms: START }] }
  },
  {
    version: "0.3.280",
    update: {
      current: "0.3.280",
      verdict: { outcome: "refused", detail: "refused: nothing was installed" }
    }
  },
  {
    version: "0.3.280",
    update: { current: "0.3.280", last_update: { outcome: "refused", at_ms: LAST_AT } }
  },
  {
    update: {
      last_update: { outcome: "applied", to: "0.3.290", at_ms: LAST_AT },
      last_check: null
    }
  }
];

const RELEASES: (ReleaseTarget | null | undefined)[] = [
  undefined,
  null,
  { version: "0.3.292", from: "fleet" },
  { version: "0.3.290", from: "installer" },
  { version: "0.3.289", from: "installer" },
  { version: "nightly", from: "fleet" }
];

afterEach(() => {
  vi.useRealTimers();
});

describe("updateCard wasm dual-run", () => {
  it("updateRows matches the oracle over every device × release", () => {
    for (const device of DEVICES) {
      for (const release of RELEASES) {
        expect(updateRows(device, NOW, release)).toEqual(updateRowsO(device, NOW, release));
      }
    }
  });

  it("the default clock is read the same way", () => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW);
    for (const device of DEVICES) {
      expect(updateRows(device)).toEqual(updateRowsO(device));
    }
  });
});
