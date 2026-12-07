/**
 * The one O1 clock (X3). Six O1 components printed `toISOString().slice(11, 19)`: UTC in exactly
 * the `HH:MM:SS` shape of local time, with no zone label, so an operator could not tell which clock
 * a step time came from. This reads the operator's own clock and always names the zone: `UTC` when
 * the machine runs in UTC, `local` otherwise. A time is never printed bare.
 */
export function opsZone(date: Date = new Date()): "UTC" | "local" {
  // getTimezoneOffset is minutes behind UTC: exactly 0 only when local time IS UTC.
  return date.getTimezoneOffset() === 0 ? "UTC" : "local";
}

export function opsClock(ms: number): string {
  const date = new Date(ms);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())} ${opsZone(date)}`;
}

/** O13: a lease is a duration, not a timestamp. 30_000 ms reads as "30 s". */
export function leaseText(ms: number): string {
  return ms > 0 && ms % 1000 === 0 ? `${ms / 1000} s` : `${ms} ms`;
}
