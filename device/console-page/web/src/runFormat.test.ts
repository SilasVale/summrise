import { describe, expect, it, beforeEach, afterEach } from "vitest";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});
import { runStateOf, runStateSentence, runStateChip, isTerminalRunState } from "./runFormat";

describe("run state vocabulary", () => {
  it("an accepted run is not a finished result", () => {
    expect(runStateOf({ id: "r1", state: "accepted", accepted: true })).toBe("accepted");
    expect(isTerminalRunState("accepted")).toBe(false);
    expect(runStateSentence("accepted")).toMatch(/not recorded/);
    expect(runStateChip("accepted")).not.toContain("chip-ok");
  });

  it("a replayed unknown state is not success, failure, empty or stopped", () => {
    expect(runStateOf({ id: "r1", state: "unknown", replayed: true })).toBe("unknown");
    expect(isTerminalRunState("unknown")).toBe(false);
    for (const s of ["succeeded", "completed", "failed", "exit ", "stopped"]) {
      expect(runStateSentence("unknown").toLowerCase()).not.toContain(s);
    }
  });

  it("a malformed answer is unknown not success", () => {
    expect(runStateOf({ id: "r1", state: "succeeded", exit_code: "0" })).toBe("unknown");
    expect(runStateOf("not json")).toBe("unknown");
  });

  it("no_such_run is a named state with a next action", () => {
    expect(runStateOf({ code: "no_such_run" })).toBe("no_such_run");
    expect(runStateSentence("no_such_run")).toMatch(/no run has that id/i);
  });

  // Guard against a parser that satisfies the honesty tests by never naming an observed result.
  it("a well-formed status answer keeps its observed state", () => {
    for (const state of ["running", "succeeded", "failed"] as const) {
      expect(
        runStateOf({
          id: "r1",
          state,
          exit_code: state === "succeeded" ? 0 : state === "failed" ? 2 : null,
          output: "",
          cursor: 1,
          next_cursor: state === "failed" ? 2 : null,
          truncated: false,
          pruned: false,
          history_recorded: true
        })
      ).toBe(state);
    }
  });

  // The device sends byte offsets as JSON integers (u64), never as strings.
  it("a numeric-cursor succeeded answer is read as succeeded", () => {
    expect(
      runStateOf({
        id: "r1",
        state: "succeeded",
        exit_code: 0,
        output: "ok",
        cursor: 12,
        next_cursor: 34,
        truncated: false,
        pruned: false,
        history_recorded: true
      })
    ).toBe("succeeded");
  });

  it("a string cursor is refused as unknown", () => {
    expect(
      runStateOf({
        id: "r1",
        state: "succeeded",
        exit_code: 0,
        output: "ok",
        cursor: "c1",
        next_cursor: null,
        truncated: false,
        pruned: false,
        history_recorded: true
      })
    ).toBe("unknown");
  });

  it("a negative cursor is refused as unknown", () => {
    expect(
      runStateOf({
        id: "r1",
        state: "succeeded",
        exit_code: 0,
        output: "ok",
        cursor: -1,
        next_cursor: null,
        truncated: false,
        pruned: false,
        history_recorded: true
      })
    ).toBe("unknown");
  });

  it("a succeeded answer with no observed exit is unknown", () => {
    expect(
      runStateOf({
        id: "r1",
        state: "succeeded",
        exit_code: null,
        output: "",
        cursor: 0,
        next_cursor: null,
        truncated: false,
        pruned: false,
        history_recorded: true
      })
    ).toBe("unknown");
  });
});
