import { describe, expect, it } from "vitest";
import { opsClock, opsZone } from "./opsTime";

// 2026-12-07T00:59:19Z
const AT = Date.UTC(2026, 11, 7, 0, 59, 19);

describe("the one O1 clock", () => {
  it("reads the local clock, never a sliced ISO string", () => {
    const date = new Date(AT);
    const expected = [
      String(date.getHours()).padStart(2, "0"),
      String(date.getMinutes()).padStart(2, "0"),
      String(date.getSeconds()).padStart(2, "0")
    ].join(":");
    expect(opsClock(AT)).toBe(`${expected} ${opsZone(date)}`);
    // The UTC slice is only correct when the machine happens to run in UTC; the zone label is what
    // makes the time unambiguous everywhere else.
    expect(opsClock(AT)).not.toBe("00:59:19");
  });

  it("always names the zone", () => {
    expect(opsClock(AT)).toMatch(/^\d{2}:\d{2}:\d{2} (UTC|local)$/);
    expect(opsZone(new Date(AT))).toBe(new Date(AT).getTimezoneOffset() === 0 ? "UTC" : "local");
  });
});
