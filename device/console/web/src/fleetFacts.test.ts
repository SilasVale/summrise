import { describe, expect, it } from "vitest";
import type { Device } from "./DeviceCard";
import { fleetFacts } from "./fleetFacts";

const machine = (id: string, online: boolean): Device => ({
  id,
  name: id,
  online,
  version: "0.3.42"
});

describe("fleetFacts — one computation behind every fleet count", () => {
  it("counts machines, not problems, so one machine with two faults is one to check", () => {
    const facts = fleetFacts(
      [machine("a", true), machine("b", false), machine("c", true)],
      ["b", "b", "c"]
    );
    expect(facts).toEqual({ total: 3, online: 2, offline: 1, needing: 2 });
  });

  it("keeps an empty fleet honest: zero online, zero offline, zero to check", () => {
    expect(fleetFacts([], [])).toEqual({ total: 0, online: 0, offline: 0, needing: 0 });
  });
});
