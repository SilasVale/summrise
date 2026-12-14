// THE ORACLE FOR THE FLEET FACTS MIGRATION.
//
// `fleetFacts.ts`'s four counts now come from wasm (`fleet_facts_json` in
// device/console-logic). This file keeps the pre-migration TypeScript verbatim as the oracle
// and asserts the migrated function answers exactly the same over a matrix: empty and
// one-sided fleets, repeated problem ids, ids no device carries, duplicated device rows,
// and the `online` field read with JS truthiness rather than a strict comparison.
import { describe, expect, it } from "vitest";
import type { Device } from "./DeviceCard";
import { fleetFacts, type FleetFacts } from "./fleetFacts";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function oracleFleetFacts(
  devices: readonly { online?: unknown }[],
  problemDeviceIds: readonly unknown[]
): FleetFacts {
  const online = devices.filter((device) => device.online).length;
  return {
    total: devices.length,
    online,
    offline: devices.length - online,
    needing: new Set(problemDeviceIds).size
  };
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const machine = (id: string, online: boolean): Device => ({ id, name: id, online, version: "0.3.42" });

const truthyRows: unknown[] = [
  { online: true },
  { online: 1 },
  { online: "yes" },
  { online: {} },
  { online: false },
  { online: 0 },
  { online: "" },
  { online: null },
  { online: undefined },
  {}
];

const generatedDevices = Array.from({ length: 50 }, (_, index) => machine(`d${index}`, index % 3 !== 0));
const generatedProblems = Array.from({ length: 35 }, (_, index) => `d${index % 7}`);

const cases: { devices: unknown[]; problems: unknown[] }[] = [
  { devices: [], problems: [] },
  { devices: [machine("a", true), machine("b", false), machine("c", true)], problems: ["b", "b", "c"] },
  { devices: [machine("a", true), machine("b", true)], problems: [] },
  { devices: [machine("a", false), machine("b", false)], problems: ["a", "b", "a"] },
  { devices: [machine("a", true)], problems: ["ghost", "ghost2", "ghost"] },
  { devices: [machine("a", true), machine("a", true)], problems: ["a", "a", "a"] },
  { devices: truthyRows, problems: ["x"] },
  { devices: [], problems: [1, "1", 1, null, null] },
  { devices: [machine("a", false)], problems: ["", ""] },
  { devices: generatedDevices, problems: generatedProblems }
];

describe("the wasm fleet facts match the pre-migration TypeScript", () => {
  it.each(cases.map((scenario, index) => [index, scenario] as const))("fleetFacts case %s", (_index, scenario) => {
    expect(
      fleetFacts(scenario.devices as Device[], scenario.problems as string[])
    ).toEqual(oracleFleetFacts(scenario.devices as { online?: unknown }[], scenario.problems));
  });
});
