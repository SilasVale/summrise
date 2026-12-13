// THE ORACLE FOR THE TERMINAL WRITE BATCHER MIGRATION.
//
// The batcher's two flag rulings now come from wasm (`terminal_batcher_*` in
// device/console-logic): never two writes at once, and kick again after a drain when more
// was owed. The pump itself — buffer, in-flight promise, send — stays in TS. This file
// pins both ruling functions against the pre-migration inline branches over the full flag
// matrix, and drives the migrated pump through the interleavings those rulings govern:
// text arriving during a flight leaves as one follow-up call, in order, never two at once.
import { describe, expect, it } from "vitest";
import { terminalBatcherAfterDrainDecision, terminalBatcherKickDecision } from "./logic";
import { createTerminalWriteBatcher } from "./terminalWriteBatcher";

// ── The pre-migration inline branches, as the oracle ─────────────────────────────────────────

function oracleKick(hasBuffered: boolean, inFlight: boolean): "start" | "pending" | "idle" {
  if (inFlight) return "pending";
  if (!hasBuffered) return "idle";
  return "start";
}

function oracleAfterDrain(pending: boolean, hasBuffered: boolean): boolean {
  return pending || hasBuffered;
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const kickMatrix: [boolean, boolean][] = [
  [true, false],
  [true, true],
  [false, true],
  [false, false]
];

const drainMatrix: [boolean, boolean][] = kickMatrix.map(([a, b]) => [a, b]);

function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

const tick = () => new Promise<void>((done) => setTimeout(done, 0));

describe("the wasm batcher rulings match the pre-migration pump", () => {
  it.each(kickMatrix.map(([hasBuffered, inFlight], index) => [index, hasBuffered, inFlight] as const))(
    "kick case %s (buffered=%s, inFlight=%s)",
    (_index, hasBuffered, inFlight) => {
      expect(terminalBatcherKickDecision(hasBuffered, inFlight)).toBe(oracleKick(hasBuffered, inFlight));
    }
  );

  it.each(drainMatrix.map(([pending, hasBuffered], index) => [index, pending, hasBuffered] as const))(
    "after-drain case %s (pending=%s, buffered=%s)",
    (_index, pending, hasBuffered) => {
      expect(terminalBatcherAfterDrainDecision(pending, hasBuffered)).toBe(oracleAfterDrain(pending, hasBuffered));
    }
  );

  it("sends the first chunk at once and everything typed during the flight as one next call", async () => {
    const sends: string[] = [];
    const gate = deferred();
    const batcher = createTerminalWriteBatcher((data) => {
      sends.push(data);
      return gate.promise;
    }, () => {});
    batcher.push("a");
    expect(sends).toEqual(["a"]);
    batcher.push("b");
    batcher.push("c");
    expect(sends).toEqual(["a"]);
    gate.resolve();
    await batcher.flush();
    expect(sends).toEqual(["a", "bc"]);
  });

  it("a flush asked for during a flight starts nothing extra when nothing arrived behind it", async () => {
    const sends: string[] = [];
    const gate = deferred();
    const batcher = createTerminalWriteBatcher((data) => {
      sends.push(data);
      return gate.promise;
    }, () => {});
    batcher.push("x");
    const flushing = batcher.flush();
    batcher.push("");
    gate.resolve();
    await flushing;
    await tick();
    expect(sends).toEqual(["x"]);
  });

  it("cancel during a flight drops what accumulated behind it", async () => {
    const sends: string[] = [];
    const gate = deferred();
    const batcher = createTerminalWriteBatcher((data) => {
      sends.push(data);
      return gate.promise;
    }, () => {});
    batcher.push("one");
    batcher.push("two");
    batcher.cancel();
    gate.resolve();
    await tick();
    expect(sends).toEqual(["one"]);
  });
});
