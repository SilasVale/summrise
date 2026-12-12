// Dual-run equivalence for the recovery.ts migration to Rust/wasm.
//
// The oracle below is the pre-migration TypeScript pure logic, copied verbatim
// (recoveryStory / journalRecovery / consoleRestartedIn and their constants) at the migration
// commit. The candidate is the same inputs through the wasm-backed recoveryStory (recovery.ts
// over the logic.ts seam). Same input must give same output over the existing cases and the
// boundaries between them: the record precedence, the five-minute floor, the console-restart
// check at both ends of its window, the host-boot match window and its clock slack.
// The Rust unit tests in device/console-logic run the identical tables natively.
// The oracle's own time spellings (spanText / clockTime / exactMoment) are the wasm-backed
// helpers format.ts and age.ts already export; they are not the module under test.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { spanText } from "./age";
import { clockTime, exactMoment } from "./format";
import { recoveryStory, type RecoveryDevice } from "./recovery";

// ── Oracle: the pre-migration pure logic, verbatim ──────────────────────────────────────────

const ORACLE_RECOVERY_FLOOR_MS = 5 * 60_000;
const ORACLE_HOST_BOOT_MATCH_MS = 2 * 60_000;
const ORACLE_CLOCK_SLACK_MS = 5_000;
const ORACLE_CONSOLE_RESTART_SENTENCE =
  "The console restarted while this machine was away, so it cannot vouch for how long it was gone.";

type OracleRecoveryDevice = {
  last_outage?: { away_ms: number; back_at_ms: number; source?: "console" | "device" | null } | null;
  last_frame_ms?: number | null;
  host?: { restarts?: unknown; uptime_s?: unknown } | null;
};

type OracleRecoveryStory = {
  text: string;
  title: string | null;
  source: "console" | "device" | "journal";
};

function oracleRecoveryStory(
  device: OracleRecoveryDevice | null | undefined,
  consoleStartedAt?: number | null
): OracleRecoveryStory | null {
  if (!device) return null;
  const outage = device.last_outage;
  if (
    outage &&
    Number.isFinite(outage.away_ms) &&
    Number.isFinite(outage.back_at_ms) &&
    outage.away_ms > 0
  ) {
    const source = outage.source === "device" ? "device" : "console";
    const beganAt = outage.back_at_ms - outage.away_ms;
    if (oracleConsoleRestartedIn(beganAt, outage.back_at_ms, consoleStartedAt)) {
      return { text: ORACLE_CONSOLE_RESTART_SENTENCE, title: exactMoment(outage.back_at_ms), source };
    }
    if (outage.away_ms < ORACLE_RECOVERY_FLOOR_MS) return null;
    return {
      text: `back after ${spanText(outage.away_ms)}`,
      title: exactMoment(outage.back_at_ms),
      source
    };
  }
  return oracleJournalRecovery(device, consoleStartedAt);
}

function oracleJournalRecovery(
  device: OracleRecoveryDevice,
  consoleStartedAt?: number | null
): OracleRecoveryStory | null {
  const restarts = device.host?.restarts as Array<{ at_ms?: unknown } | null> | undefined;
  const uptimeSeconds = device.host?.uptime_s;
  if (!Array.isArray(restarts) || restarts.length < 2) return null;
  if (
    typeof uptimeSeconds !== "number" ||
    !Number.isFinite(uptimeSeconds) ||
    uptimeSeconds < 0
  ) {
    return null;
  }
  const reference =
    typeof device.last_frame_ms === "number" && Number.isFinite(device.last_frame_ms)
      ? device.last_frame_ms
      : Date.now();
  const hostBootAt = reference - uptimeSeconds * 1000;

  let bootIndex = -1;
  for (let index = 0; index < restarts.length; index += 1) {
    const at = restarts[index]?.at_ms;
    if (typeof at !== "number" || !Number.isFinite(at)) continue;
    if (at < hostBootAt - ORACLE_CLOCK_SLACK_MS) continue;
    if (at - hostBootAt > ORACLE_HOST_BOOT_MATCH_MS) continue;
    bootIndex = index;
  }
  if (bootIndex < 0 || bootIndex + 1 >= restarts.length) return null;
  const backAt = restarts[bootIndex]?.at_ms;
  const beforeAt = restarts[bootIndex + 1]?.at_ms;
  if (
    typeof backAt !== "number" ||
    typeof beforeAt !== "number" ||
    !Number.isFinite(backAt) ||
    !Number.isFinite(beforeAt)
  ) {
    return null;
  }
  const gap = backAt - beforeAt;
  if (gap <= 0) return null;
  if (oracleConsoleRestartedIn(beforeAt, backAt, consoleStartedAt)) {
    return { text: ORACLE_CONSOLE_RESTART_SENTENCE, title: exactMoment(backAt), source: "journal" };
  }
  if (gap < ORACLE_RECOVERY_FLOOR_MS) return null;
  return {
    text: `back after ${spanText(gap)} (the machine's journal recorded its boot at ${clockTime(backAt)})`,
    title: exactMoment(backAt),
    source: "journal"
  };
}

function oracleConsoleRestartedIn(
  beganAt: number,
  backAt: number,
  consoleStartedAt: number | null | undefined
): boolean {
  if (typeof consoleStartedAt !== "number" || !Number.isFinite(consoleStartedAt)) return false;
  return consoleStartedAt > beganAt && consoleStartedAt <= backAt;
}

// ── Cases: the existing suite's tables and the boundaries between them ─────────────────────

const HOUR = 3_600_000;
const MINUTE = 60_000;
/** The measured CPH shape: the host booted on return, after a 14 h 57 m boot gap. */
const BACK_BOOT = new Date(2026, 10, 8, 8, 51, 43).getTime();
const PREVIOUS_BOOT = BACK_BOOT - (14 * HOUR + 57 * MINUTE + 59_000);

function cph(): OracleRecoveryDevice {
  return {
    last_frame_ms: BACK_BOOT + 1_000,
    host: {
      uptime_s: 5,
      restarts: [
        { at_ms: BACK_BOOT + 44 * MINUTE, version: "0.3.292" },
        { at_ms: BACK_BOOT, version: "0.3.289" },
        { at_ms: PREVIOUS_BOOT, version: "0.3.289" }
      ]
    }
  };
}

const BACK_AT = new Date(2026, 10, 8, 10, 20, 0).getTime();

type Case = {
  name: string;
  device: OracleRecoveryDevice | null | undefined;
  consoleStartedAt?: number | null;
};

const cases: Case[] = [
  { name: "no row at all", device: null },
  { name: "undefined row", device: undefined },
  { name: "empty row", device: {} },
  { name: "empty host", device: { host: null } },
  {
    name: "console pair states its duration",
    device: { last_outage: { away_ms: 41 * MINUTE, back_at_ms: BACK_AT } },
    consoleStartedAt: BACK_AT + HOUR
  },
  {
    name: "the floor is a recovery",
    device: { last_outage: { away_ms: ORACLE_RECOVERY_FLOOR_MS, back_at_ms: BACK_AT } },
    consoleStartedAt: BACK_AT + HOUR
  },
  {
    name: "one millisecond under the floor is a blip",
    device: { last_outage: { away_ms: ORACLE_RECOVERY_FLOOR_MS - 1, back_at_ms: BACK_AT } },
    consoleStartedAt: BACK_AT + HOUR
  },
  {
    name: "zero away falls through to the journal",
    device: { last_outage: { away_ms: 0, back_at_ms: BACK_AT } },
    consoleStartedAt: BACK_AT + HOUR
  },
  {
    name: "negative away falls through to the journal",
    device: { last_outage: { away_ms: -1000, back_at_ms: BACK_AT } },
    consoleStartedAt: BACK_AT + HOUR
  },
  {
    name: "NaN away falls through to the journal",
    device: { last_outage: { away_ms: Number.NaN, back_at_ms: BACK_AT } },
    consoleStartedAt: BACK_AT + HOUR
  },
  {
    name: "infinite away falls through to the journal",
    device: { last_outage: { away_ms: Number.POSITIVE_INFINITY, back_at_ms: BACK_AT } },
    consoleStartedAt: BACK_AT + HOUR
  },
  {
    name: "NaN back is not a pair",
    device: { last_outage: { away_ms: 41 * MINUTE, back_at_ms: Number.NaN } },
    consoleStartedAt: BACK_AT + HOUR
  },
  {
    name: "the served device source survives",
    device: { last_outage: { away_ms: 41 * MINUTE, back_at_ms: BACK_AT, source: "device" } },
    consoleStartedAt: BACK_AT + HOUR
  },
  {
    name: "the served console source survives",
    device: { last_outage: { away_ms: 41 * MINUTE, back_at_ms: BACK_AT, source: "console" } },
    consoleStartedAt: BACK_AT + HOUR
  },
  {
    name: "the pair wins over the journal",
    device: { ...cph(), last_outage: { away_ms: 41 * MINUTE, back_at_ms: BACK_AT } },
    consoleStartedAt: BACK_AT + HOUR
  },
  {
    name: "the console restarted half-way through the pair",
    device: { last_outage: { away_ms: 41 * MINUTE, back_at_ms: BACK_AT, source: "device" } },
    consoleStartedAt: BACK_AT - (41 * MINUTE) / 2
  },
  {
    name: "a console that started exactly at the return still missed the silence",
    device: { last_outage: { away_ms: 41 * MINUTE, back_at_ms: BACK_AT } },
    consoleStartedAt: BACK_AT
  },
  {
    name: "a console that started one ms after the return can vouch",
    device: { last_outage: { away_ms: 41 * MINUTE, back_at_ms: BACK_AT } },
    consoleStartedAt: BACK_AT + 1
  },
  {
    name: "an unread console start states the pair without the check",
    device: { last_outage: { away_ms: 41 * MINUTE, back_at_ms: BACK_AT } },
    consoleStartedAt: null
  },
  {
    name: "the CPH journal gap",
    device: cph(),
    consoleStartedAt: BACK_BOOT + HOUR
  },
  {
    name: "the console restarted inside the journal gap",
    device: cph(),
    consoleStartedAt: PREVIOUS_BOOT + MINUTE
  },
  {
    name: "a console that started exactly at the journal return missed it too",
    device: cph(),
    consoleStartedAt: BACK_BOOT
  },
  {
    name: "an ordinary app restart is not the machine's boot",
    device: {
      last_frame_ms: BACK_BOOT + 44 * MINUTE + MINUTE,
      host: {
        uptime_s: (44 * MINUTE + MINUTE) / 1000,
        restarts: [
          { at_ms: BACK_BOOT + 44 * MINUTE, version: "0.3.292" },
          { at_ms: BACK_BOOT - 3 * HOUR, version: "0.3.289" }
        ]
      }
    },
    consoleStartedAt: BACK_BOOT + HOUR
  },
  {
    name: "a journal gap under the floor draws nothing",
    device: {
      last_frame_ms: BACK_BOOT + 1_000,
      host: {
        uptime_s: 1,
        restarts: [
          { at_ms: BACK_BOOT, version: "0.3.42" },
          { at_ms: BACK_BOOT - 2 * MINUTE, version: "0.3.42" }
        ]
      }
    },
    consoleStartedAt: BACK_BOOT + HOUR
  },
  {
    name: "one boot has no earlier boot to close a gap",
    device: {
      last_frame_ms: BACK_BOOT + 1_000,
      host: { uptime_s: 1, restarts: [{ at_ms: BACK_BOOT, version: "0.3.42" }] }
    },
    consoleStartedAt: BACK_BOOT + HOUR
  },
  {
    name: "restarts without a frame uptime draw nothing",
    device: { host: { restarts: cph().host?.restarts } },
    consoleStartedAt: BACK_BOOT + HOUR
  },
  {
    name: "an uptime without a journal draws nothing",
    device: { host: { uptime_s: 5 } },
    consoleStartedAt: BACK_BOOT + HOUR
  },
  {
    name: "a negative uptime is not a machine uptime",
    device: {
      last_frame_ms: BACK_BOOT,
      host: { uptime_s: -5, restarts: [{ at_ms: BACK_BOOT }, { at_ms: PREVIOUS_BOOT }] }
    },
    consoleStartedAt: BACK_BOOT + HOUR
  },
  {
    name: "a non-number boot time is skipped, not matched",
    device: {
      last_frame_ms: BACK_BOOT + 1_000,
      host: {
        uptime_s: 5,
        restarts: [{ at_ms: String(BACK_BOOT) }, { at_ms: BACK_BOOT }, { at_ms: PREVIOUS_BOOT }]
      }
    },
    consoleStartedAt: BACK_BOOT + HOUR
  },
  {
    name: "a null journal entry is skipped, not matched",
    device: {
      last_frame_ms: BACK_BOOT + 1_000,
      host: {
        uptime_s: 5,
        restarts: [null, { at_ms: BACK_BOOT }, { at_ms: PREVIOUS_BOOT }]
      }
    },
    consoleStartedAt: BACK_BOOT + HOUR
  },
  {
    name: "a NaN frame moment falls back to the shell clock",
    device: { ...cph(), last_frame_ms: Number.NaN },
    consoleStartedAt: BACK_BOOT + HOUR
  }
];

describe("recoveryStory matches the pre-migration logic", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(BACK_BOOT + HOUR);
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  for (const testCase of cases) {
    it(testCase.name, () => {
      // The table deliberately includes runtime shapes the types refuse (a string at_ms, a null
      // journal entry): the fleet row is JSON, and the old code was total over it.
      expect(recoveryStory(testCase.device as RecoveryDevice, testCase.consoleStartedAt)).toEqual(
        oracleRecoveryStory(testCase.device, testCase.consoleStartedAt)
      );
    });
  }
});
