import type { DeviceUpdate, HostFacts } from "./api";
import { exactMoment } from "./format";
import { updateStoryChannel, updateStoryProcessStartMs, updateStoryStartedData } from "./logic";

/**
 * THE DEVICE'S OWN ACCOUNT OF ITS LAST START, AND THE ONE UPDATE FACT THAT IS NEW.
 *
 * The console cannot tell a machine that slept from one an update broke: it knows only that frames
 * stopped. So it says the silence (`offline · last seen 7m ago`) and, beside it, the device's own
 * account of when the running process began. This module builds that line from the section the
 * device sent — the verdict's `detail`, the updater's last answer — and the newest entry in the
 * host frame's `restarts` journal, which is when this process started. It adds only the age and the
 * one word the operator uses for an applied release ("updated").
 *
 * THE START IS THE FACT THE CHIPS CANNOT STATE. The fleet row's chip and the header's chip carry
 * the running version; they cannot say when it began. So a start sentence is drawn with its age
 * even when its version repeats the chip:
 *
 *   started 24m ago                              a machine that restarted without changing version
 *   started 2h ago (updated 12m ago)             an answer that arrived inside this start
 *   started 0.3.275 · 2h ago                     a start naming a version the chip does not show
 *   update to 0.3.276 refused                    the updater's refusal, inside this start
 *   update to 0.3.276 rolled back to 0.3.275     the updater's rollback, inside this start
 *   refused: nothing was installed               the device's own current sentence
 *
 * **ONE VERSION PER SURFACE.** The chip (or Home's Version cell) already states what runs; a start
 * that repeats it keeps only the moment, because the same number twice in one screen was read as
 * two facts. A start naming a version the surface does not show is the contradiction the operator
 * needs, and it is kept as written.
 *
 * Without a journal moment the console cannot age the start, and a repeated version has nothing
 * new to say, so it draws no line rather than invent a time.
 *
 * NO SENTENCE ATTACHES AN UPDATE TO A START IT PREDATES. `last_update.at_ms` belongs to a process
 * (the one that folded the answer in); the newest entry in the host frame's `restarts` journal is
 * when the running process started. An answer before that moment is history — the running version
 * proves it took — so the start line says nothing about it. The Machine tab still shows the answer,
 * labelled as before this start (`UpdateStoryLine`). Without either moment the console cannot prove
 * the answer belongs to this start, and says nothing about the update rather than guess.
 *
 * THE SAME JOURNAL NAMES THE CHANNEL. The newest restart records the release the running process
 * started from; the launcher's current generation is the fallback for a device whose journal
 * predates the field. `updateChannel` is that one rule for both surfaces, so the fleet row and the
 * Machine line cannot disagree about which channel the "behind" comparison is about.
 *
 * The decisions are Rust (`update_story_*` in `device/console-logic`, reached through `./logic`):
 * the start line with its update clause, the channel and the start moment. What stays here is the
 * clock read the default `nowMs` needs, the spelling of the title's moment (`exactMoment`) and the
 * types.
 */
export type StartStoryContext = {
  /** When the running process started, from the host frame's newest restart entry. */
  startedAtMs?: number | null;
  /** The version the surface shows beside this line, so the line does not repeat it for nothing. */
  shownVersion?: string | null;
  /**
   * True when the surface has its own version column or badge beside this sentence (Home's fleet
   * row). The row then states only when the start was; a start naming a different version is still
   * the contradiction that must be kept.
   */
  versionElsewhere?: boolean;
  /** The clock the age is read against; the components leave it to `Date.now()`. */
  nowMs?: number;
  /**
   * True when the page draws the update card beside this line (the Machine tab's `Updates`).
   *
   * **THE CARD OWNS THE UPDATE ANSWER THERE.** The card states the running version and its
   * current/behind/ahead answer, and it dates the updater's last answer; a parenthetical
   * `(updated 12m ago)` beside the start would say the same thing twice. So on that page the line
   * keeps only when the start was — the version and the update answer itself stay on the card.
   */
  updateShown?: boolean;
};

/** The sentence a surface draws, and the exact instant its `title` should carry when it is a start. */
export type StartStory = {
  text: string;
  title: string | null;
};

export function startedStory(
  update: DeviceUpdate | null | undefined,
  context: StartStoryContext = {}
): StartStory | null {
  const data = updateStoryStartedData(update, context, context.nowMs ?? Date.now());
  if (data === null) return null;
  return {
    text: data.text,
    title: data.startedAtMs === null ? null : exactMoment(data.startedAtMs)
  };
}

/**
 * The sentence alone, for callers that only draw text. It is exactly `startedStory(...).text`, so
 * there is one source of truth for the line and its title.
 */
export function startedLine(
  update: DeviceUpdate | null | undefined,
  context: StartStoryContext = {}
): string | null {
  return startedStory(update, context)?.text ?? null;
}

/**
 * The channel the running process started from, or null when neither fact names one.
 *
 * THE JOURNAL IS THE CLOSER FACT. `host.restarts[0]` is this process's own entry: it says the
 * release the running app started from, which is the channel the "running v…" half of the update
 * line describes. The launcher's `host.update.current.channel` is the generation it trusts on disk,
 * and it is the fallback only because a build whose journal predates the channel field still has the
 * sidecar. On the measured 84T the sidecar was null and the journal said `canary`; the console read
 * only the sidecar and printed "channel not reported" about a machine whose own panel said
 * `Channel canary`.
 *
 * A blank string is not a channel: a field the device wrote empty is a field it did not report.
 */
export function updateChannel(device: {
  host?: Pick<HostFacts, "restarts" | "update"> | null;
}): string | null {
  return updateStoryChannel(device);
}

/**
 * The moment the running process started, from the host frame's own boot journal.
 *
 * `host.restarts` is the device's record of its own boots, newest first; the newest entry is this
 * process. The machine's `uptime_s` is not that fact — it is how long the host has been up — and a
 * line built from it could attach an old answer to a start it predates.
 */
export function processStartMs(device: {
  host?: { restarts?: { at_ms?: number }[] | null } | null;
}): number | null {
  return updateStoryProcessStartMs(device);
}
