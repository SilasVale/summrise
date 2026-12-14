import { describe, expect, it } from "vitest";
import { sameJson } from "./sameJson";

// The answer shapes this guards: a parsed audit window (flat rows, optional members) and the fleet
// list (nested host facts). Both sides come from JSON.parse, so absent members are absent, not
// undefined.
const line = { ts_ms: 1, kind: "mcp", status: 200, tool: "runs.exec", sentence: "Ran a command" };

describe("sameJson", () => {
  it("holds for equal primitives, arrays and objects", () => {
    expect(sameJson(1, 1)).toBe(true);
    expect(sameJson("a", "a")).toBe(true);
    expect(sameJson(null, null)).toBe(true);
    expect(sameJson([line, line], [{ ...line }, { ...line }])).toBe(true);
    expect(sameJson({ a: 1, b: [true, null, "x"] }, { a: 1, b: [true, null, "x"] })).toBe(true);
  });

  it("fails on one changed member, at any depth", () => {
    expect(sameJson(line, { ...line, status: 500 })).toBe(false);
    expect(sameJson([line], [])).toBe(false);
    expect(sameJson({ host: { sessions: [{ state: "active" }] } }, { host: { sessions: [{ state: "idle" }] } })).toBe(false);
    expect(sameJson({ a: undefined }, {})).toBe(false);
  });

  it("does not read a different shape as equal", () => {
    expect(sameJson([], {})).toBe(false);
    expect(sameJson({ a: 1 }, [1])).toBe(false);
    expect(sameJson("1", 1)).toBe(false);
    expect(sameJson(null, {})).toBe(false);
  });

  it("keeps the old array's identity when a re-read is the same window", () => {
    const held = [line];
    const reread = [{ ...line }];
    expect(reread).not.toBe(held);
    expect(sameJson(held, reread)).toBe(true);
  });
});
