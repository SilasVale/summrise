import type { Device } from "./DeviceCard";

/**
 * The fleet's counts, computed once.
 *
 * Home used to derive the same four numbers twice: once for the "Your machines" subline and again
 * for the summary cards, with the attention block holding a third copy of the verdict. A reader who
 * saw two different sentences could not tell which was the current count, and a change to one rule
 * left the other stale. Every surface now reads this one result; the cards present the totals and
 * the attention block (the side drawer) keeps the detail of WHICH machines need a person.
 */
export type FleetFacts = {
  total: number;
  online: number;
  offline: number;
  /** Machines, not problems: one machine with two faults is one machine to check. */
  needing: number;
};

export function fleetFacts(
  devices: readonly Device[],
  problemDeviceIds: readonly string[]
): FleetFacts {
  const online = devices.filter((device) => device.online).length;
  return {
    total: devices.length,
    online,
    offline: devices.length - online,
    needing: new Set(problemDeviceIds).size
  };
}
