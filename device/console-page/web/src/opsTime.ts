import { opsClockDecision, opsLeaseTextDecision, opsZoneDecision } from "./logic";

/**
 * The one O1 clock (X3). Six O1 components printed `toISOString().slice(11, 19)`: UTC in exactly
 * the `HH:MM:SS` shape of local time, with no zone label, so an operator could not tell which clock
 * a step time came from. This reads the operator's own clock and always names the zone: `UTC` when
 * the machine runs in UTC, `local` otherwise. A time is never printed bare.
 *
 * The label, the padded spelling and the lease words are Rust's (`ops_*_json` in
 * device/console-logic, via `./logic`). Only the readings are this seam's: the local components
 * and the `getTimezoneOffset()` value, DST edges included, which only the page's `Date` can give.
 */
export function opsZone(date: Date = new Date()): "UTC" | "local" {
  // getTimezoneOffset is minutes behind UTC: exactly 0 only when local time IS UTC.
  return opsZoneDecision(date.getTimezoneOffset()) as "UTC" | "local";
}

export function opsClock(ms: number): string {
  const date = new Date(ms);
  return opsClockDecision(date.getHours(), date.getMinutes(), date.getSeconds(), date.getTimezoneOffset());
}

/** O13: a lease is a duration, not a timestamp. 30_000 ms reads as "30 s". */
export function leaseText(ms: number): string {
  return opsLeaseTextDecision(ms);
}
