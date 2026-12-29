// THE ORACLE FOR THE RUN HONESTY MIGRATION.
//
// `runHonesty.ts`'s state-to-caveat mapping now comes from wasm (`run_limitation_json`,
// `run_limit_detail_json` in device/console-logic). The two const tables stay in TS as the
// parity surface the run-limits contract gate reads, which makes them the oracle here:
// this file keeps the pre-migration mapping functions verbatim over those tables and
// asserts the migrated functions return byte-identical fixed copy for every state —
// including names outside the `RunState` union, which take the same default branches.
import { describe, expect, it, beforeEach, afterEach } from "vitest";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});
import { RUN_LIMIT_DETAILS, RUN_LIMITATIONS, runLimitDetail, runLimitation } from "./runHonesty";
import type { RunState } from "./runFormat";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function oracleRunLimitation(s: RunState): string {
  switch (s) {
    case "accepted":
      return RUN_LIMITATIONS.accepted;
    case "unknown":
      return RUN_LIMITATIONS.unknown;
    case "no_such_run":
      return RUN_LIMITATIONS.finalRecord;
    default:
      return "";
  }
}

function oracleRunLimitDetail(s: RunState): string {
  if (s === "succeeded" || s === "failed") return "";
  const parts: string[] = [];
  if (s === "accepted") parts.push(RUN_LIMIT_DETAILS.accepted);
  else if (s === "unknown") parts.push(RUN_LIMIT_DETAILS.unknown);
  else if (s === "no_such_run") parts.push(RUN_LIMIT_DETAILS.finalRecord);
  if (s === "unknown") parts.push(RUN_LIMIT_DETAILS.replayed);
  parts.push(RUN_LIMIT_DETAILS.dedupe, RUN_LIMIT_DETAILS.exit, RUN_LIMIT_DETAILS.worker);
  return parts.join(" ");
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const states = [
  "accepted",
  "running",
  "succeeded",
  "failed",
  "unknown",
  "no_such_run",
  "replayed",
  "",
  "bogus",
  "Accepted"
] as unknown as RunState[];

describe("the wasm run honesty mapping matches the pre-migration TypeScript", () => {
  it.each(states.map((state, index) => [index, state] as const))("runLimitation case %s (%s)", (_index, state) => {
    expect(runLimitation(state)).toBe(oracleRunLimitation(state));
  });

  it.each(states.map((state, index) => [index, state] as const))("runLimitDetail case %s (%s)", (_index, state) => {
    expect(runLimitDetail(state)).toBe(oracleRunLimitDetail(state));
  });

  it("keeps the fixed copy free of any second output channel", () => {
    const all = [...Object.values(RUN_LIMITATIONS), ...Object.values(RUN_LIMIT_DETAILS)].join(" ");
    for (const leak of ["/home/", "/tmp/", "Bearer ", "srm_", "token=", "secret="]) {
      expect(all.toLowerCase()).not.toContain(leak.toLowerCase());
    }
    expect(runLimitDetail("unknown").match(/run it again/g)).toHaveLength(1);
    expect(runLimitDetail("unknown")).not.toContain("exit 0");
  });
});
