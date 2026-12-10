import { spanText } from "./age";
import { seenAgo } from "./format";

/**
 * The epoch facts `/fleet` and `/health` serve, as the page draws them.
 *
 * Everything here is a pure read of fields an older console may not send: each reader answers
 * `null` (or nothing) for an absent member, never a zero or an invented moment. The numbers come
 * from the console's own answer, so the page states them in words and never dumps raw
 * milliseconds at a reader.
 */

/** What one machine's `/fleet` row says about its applied epoch; every member is optional. */
export type EpochView = {
  epoch?: number | null;
  epoch_confirmed_at_ms?: number | null;
  control_pending?: boolean | null;
};

/** The aggregate control counts `/health` serves. */
export type ControlCounts = { control_pending?: number; control_stuck?: number };

/**
 * A whole, non-negative epoch, or null.
 *
 * An epoch is an integer the console assigned; a fraction, a negative or a NaN is not one, and
 * drawing it (or rounding it) would name an epoch that never existed.
 */
export function epochNumber(epoch: number | null | undefined): number | null {
  return typeof epoch === "number" && Number.isInteger(epoch) && epoch >= 0 ? epoch : null;
}

/**
 * A duration in milliseconds in the page's one age spelling ("2m 30s"), or null.
 *
 * Zero and negative values are not durations to draw: a bound the console did not state must
 * leave the line absent rather than read as "0s".
 */
export function durationText(ms: number | null | undefined): string | null {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms <= 0) return null;
  return spanText(ms);
}

/** A bound that can be compared against, or null: only a positive finite number is one. */
function usableBound(ms: number | null | undefined): number | null {
  return typeof ms === "number" && Number.isFinite(ms) && ms > 0 ? ms : null;
}

/**
 * How long ago an epoch was confirmed, in words.
 *
 * The age is bounded by the longest life an epoch credential may have: past that bound the exact
 * number stops being a fact the operator can act on (the credential is stale whatever it says),
 * so the sentence says "more than 10m ago" instead of counting upward forever. An unusable bound
 * is no bound: the age is still formatted, never dropped.
 */
export function confirmedText(
  atMs: number | null | undefined,
  nowMs: number,
  boundMs?: number | null
): string | null {
  if (typeof atMs !== "number" || !Number.isFinite(atMs)) return null;
  const ageMs = Math.max(0, nowMs - atMs);
  const bound = usableBound(boundMs);
  if (bound !== null && ageMs > bound) return `more than ${spanText(bound)} ago`;
  return seenAgo(atMs, nowMs);
}

/**
 * The epoch line: "#12 · confirmed 8s ago", "#12" when the confirmation is not known, or null
 * when the machine never reported an epoch (an older console, so the row is not drawn).
 */
export function epochLine(
  view: EpochView,
  nowMs: number,
  boundMs?: number | null
): string | null {
  const epoch = epochNumber(view.epoch);
  if (epoch === null) return null;
  const confirmed = confirmedText(view.epoch_confirmed_at_ms, nowMs, boundMs);
  return `#${epoch}` + (confirmed === null ? "" : ` · confirmed ${confirmed}`);
}

/** Whether the console still owes this machine an epoch fact. Only `true` is owed. */
export function controlPending(view: EpochView): boolean {
  return view.control_pending === true;
}

/** A count worth stating, or null: zero is "nothing owed", and an absent field is not a zero. */
function positiveCount(value: number | undefined): number | null {
  return typeof value === "number" && Number.isInteger(value) && value > 0 ? value : null;
}

/**
 * The aggregate control counts as one sentence each; zero and absent draw nothing.
 *
 * A stuck count wins over a pending one because stuck is a subset that has waited past the
 * console's gate: saying both would count the same facts twice.
 */
export function aggregateControl(counts: ControlCounts | null | undefined): string[] {
  if (counts === null || counts === undefined) return [];
  const stuck = positiveCount(counts.control_stuck);
  if (stuck !== null) {
    return [`${stuck} epoch ${stuck === 1 ? "fact" : "facts"} stuck past the delivery gate`];
  }
  const pending = positiveCount(counts.control_pending);
  if (pending !== null) {
    return [`${pending} epoch ${pending === 1 ? "fact" : "facts"} still being delivered`];
  }
  return [];
}
