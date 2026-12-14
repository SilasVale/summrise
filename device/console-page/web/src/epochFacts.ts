import {
  epochAggregateControl,
  epochConfirmedText,
  epochControlPending,
  epochDurationText,
  epochLine as epochLineWasm,
  epochNumber as epochNumberWasm
} from "./logic";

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
  return epochNumberWasm(epoch);
}

/**
 * A duration in milliseconds in the page's one age spelling ("2m 30s"), or null.
 *
 * Zero and negative values are not durations to draw: a bound the console did not state must
 * leave the line absent rather than read as "0s".
 */
export function durationText(ms: number | null | undefined): string | null {
  return epochDurationText(ms);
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
  return epochConfirmedText(atMs, nowMs, boundMs);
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
  return epochLineWasm(view, nowMs, boundMs);
}

/** Whether the console still owes this machine an epoch fact. Only `true` is owed. */
export function controlPending(view: EpochView): boolean {
  return epochControlPending(view);
}

/**
 * The aggregate control counts as one sentence each; zero and absent draw nothing.
 *
 * A stuck count wins over a pending one because stuck is a subset that has waited past the
 * console's gate: saying both would count the same facts twice.
 */
export function aggregateControl(counts: ControlCounts | null | undefined): string[] {
  return epochAggregateControl(counts);
}
