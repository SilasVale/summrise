import type { HostFacts } from "./api";
import { spanText } from "./age";
import { clockTime, exactMoment } from "./format";
import { recoveryStoryDecision } from "./logic";

/**
 * THE RECOVERY LINE: WAS THIS MACHINE AWAY, AND FOR HOW LONG, BEFORE IT CAME BACK?
 *
 * A machine that was gone for a day comes back `online` with a fresh `started 27m ago`; the outage
 * is nowhere on the page (audit-44 F12). This module builds the one muted sentence beside the start
 * that says how long it was gone, from the two records the console actually has:
 *
 *   back after 14 h 57 m (the device's journal recorded its boot at 08:51)
 *   back after 41 m
 *   The console restarted while this machine was away, so it cannot vouch for how long it was gone.
 *
 * **THREE RECORDS, ONE RULE: THE GAP MUST BE PROVEN.** The console's own channel pair
 * (`last_outage`: a `device.left` and the `device.joined` that closed it) is the exact gap between
 * the last frame before the silence and the first after, so it is preferred and stated without
 * qualification. When that pair was never written — the measured CPH vanished without the console
 * writing a close — the device's own measured channel gap is served in the same `last_outage` with
 * `source: "device"`: the console never paired the join, so the duration is the device's fact. The
 * device's boot journal is the last fallback: the entry at the machine's host boot (the frame's
 * `uptime_s` proves which one) is the return, and the entry before it is the last boot the journal
 * knows. The line then says the gap is the journal's, never that the console saw a frame there.
 * A machine with no record draws no line: the page does not estimate a gap.
 *
 * **A CONSOLE THAT RESTARTED IN THE GAP CANNOT VOUCH.** The console's start time (`/health`'s
 * uptime) inside either gap means part of that silence was the console's own downtime, not the
 * machine's absence; the duration is withheld and the sentence says why. Without that check a
 * console restart would be charged to the machine.
 *
 * **FIVE MINUTES IS THE FLOOR.** A channel blip is not a recovery: an apply that restarts the app
 * closes and reopens the channel in seconds, and `back after 2 s` beside the start is noise, not
 * news. This is the same floor the fleet row used when it first drew this sentence (8e37d89).
 *
 * The decision itself is Rust (`recovery_story_json` in `device/console-logic`, via the
 * `logic.ts` seam): which record wins, the floor, the restart check and the boot-journal match.
 * This file keeps the public types and the sentence assembly, whose time spellings are the
 * wasm-backed `spanText` / `clockTime` / `exactMoment` above, and `Date.now()` for the one
 * default the Rust side cannot own.
 */

/** A recovery shorter than this is a blip, not news. */
export const RECOVERY_FLOOR_MS = 5 * 60_000;

/** What a recovery line needs from the fleet row: the console's pair, the frame, and the journal. */
export type RecoveryDevice = {
  last_outage?: { away_ms: number; back_at_ms: number; source?: "console" | "device" | null } | null;
  last_frame_ms?: number | null;
  host?: Pick<HostFacts, "restarts" | "uptime_s"> | null;
};

export type RecoveryStory = {
  text: string;
  /** The exact return instant for the line's title; absent when the return itself is unproven. */
  title: string | null;
  /** The record the gap came from; the journal form names it in the sentence. */
  source: "console" | "device" | "journal";
};

/** The sentence a console that restarted inside the gap draws instead of a duration. */
export const CONSOLE_RESTART_SENTENCE =
  "The console restarted while this machine was away, so it cannot vouch for how long it was gone.";

/**
 * The recovery sentence for one machine, or `null` when no gap is proven.
 *
 * `consoleStartedAt` is `/health`'s uptime turned into the moment this console process began; absent
 * when that read failed, in which case the gap is stated without the restart check rather than
 * guessed at.
 */
export function recoveryStory(
  device: RecoveryDevice | null | undefined,
  consoleStartedAt?: number | null
): RecoveryStory | null {
  const decision = recoveryStoryDecision(device, consoleStartedAt, Date.now());
  if (decision === null) return null;
  const title = exactMoment(decision.title_ms);
  switch (decision.kind) {
    case "restart":
      return { text: CONSOLE_RESTART_SENTENCE, title, source: decision.source };
    case "outage":
      return { text: `back after ${spanText(decision.away_ms)}`, title, source: decision.source };
    case "journal":
      return {
        text: `back after ${spanText(decision.gap_ms)} (the machine's journal recorded its boot at ${clockTime(decision.title_ms)})`,
        title,
        source: "journal"
      };
  }
}
