import type {
  AuditLine,
  Device,
  MachineDayAnswer,
  MachineReadAnswer
} from "./api";
import { shortId } from "./format";
import {
  fleetContributionDecision,
  fleetDayDecision,
  fleetDayNoteDecision,
  fleetPlanDecision,
  fleetSentenceDecision,
  mergeFleetRowsDecision
} from "./logic";
import { machineCallRows } from "./machineRows";

/**
 * **THE FLEET'S RECORD (round 13).** Rounds 8–12 made one machine's own journal readable and drew
 * it on that machine's window, and counted its day. A fleet window still drew only the console's
 * rows, because no single journal answers for a fleet, and its day counted only the console's audit.
 * This module is the page's answer to that: a bounded plan over the fleet's online machines, the
 * rows their newest pages add, the sum of their direct calls, and the sentences that say what the
 * fan-out did and did not read.
 *
 * Five facts the functions keep apart, each one a test:
 *
 * 1. **A machine that was not asked is not a machine whose journal was empty.** Offline machines
 *    cannot answer; a fleet larger than the cap is cut at a stated number; both are named.
 * 2. **A read in flight is not a "not counted".** The day note stays silent while a read the page
 *    started is still out, so a slow machine is not reported as a machine that failed.
 * 3. **A journal-less machine is complete, not missing.** Its calls are all in the console's audit.
 * 4. **The console's row wins the same call.** The machine's journal holds every proxied call too;
 *    the trace is the join, and a row without one falls back to its device, its clock, its tool and
 *    its outcome — never to two machines' clocks alone.
 * 5. **The day's number is a floor when anything was cut or missed**, and the sentences say so.
 */

/**
 * The most machines a fleet window asks in one fan-out.
 *
 * A fixed number is a cost the page can state: each asked machine costs one `journal.read` and one
 * `journal.day` per 30 s, on top of the console's own audit read. The cap is on *asking*, not on
 * drawing — a bigger fleet still draws every console row, and the machines beyond the cap are named
 * as not asked so the operator knows which direct calls only a machine window can show.
 */
export const FLEET_MACHINES = 8;

/** A fleet window's machines, split by what the page can ask. */
export type FleetPlan = {
  /** Online machines, in the fleet's order, at most [`FLEET_MACHINES`]. */
  asked: Device[];
  /** Online machines the cap left out, in the fleet's order. */
  beyond: Device[];
  /** Machines the fleet knows but that are not online: a read would only wait for a timeout. */
  offline: Device[];
};

/**
 * The machines a fleet window asks, in the fleet's own order.
 *
 * The order is the fleet list's, not this page's: the cap falls on the same machines on every
 * render, so the window does not reshuffle which direct calls it shows. Offline machines are kept
 * apart from the ones beyond the cap because they are two different facts: one cannot answer, the
 * other was not asked.
 */
export function fleetPlan(devices: readonly Device[]): FleetPlan {
  return fleetPlanDecision(devices, FLEET_MACHINES);
}

/**
 * One machine's two reads for a fleet window.
 *
 * Both facts stay apart, exactly as they do in the machine window: the page's newest journal page
 * answers "what did this machine run", and `journal.day` answers "how many of today's calls came
 * straight to it". Either can fail or be `unknown` on its own.
 */
export type FleetMachineRead = {
  device: Device;
  page: {
    state: "idle" | "reading" | "read" | "failed";
    answer: MachineReadAnswer | null;
    error: string | null;
  };
  day: {
    state: "idle" | "reading" | "read" | "failed";
    answer: MachineDayAnswer | null;
    error: string | null;
  };
};

/** What a row's machine is called: the fleet's name when it has one, else the id's short form. */
function label(device: Device): string {
  return device.name ?? shortId(device.id);
}

/**
 * Whether this machine answered for its journal window with something the page can draw.
 *
 * **AN ANSWER IN HAND IS AN ANSWER WHILE IT IS REFRESHED (round 13).** The hook keeps the last page
 * in hand while a new read is out — and keeps it when that read fails — so a 30 s refresh must not
 * blink the machine's rows away. The state matters only when there is no answer: a failed first
 * read and a read still in flight both draw nothing, and the footer says which.
 */
function pageAnswered(read: FleetMachineRead): boolean {
  const answer = read.page.answer;
  return answer !== null && !answer.unknown && answer.journal;
}

/**
 * The calls the machines' own journals hold, as rows of the timeline.
 *
 * Only the doors the console cannot have are drawn (`machineCallRows` owns that rule); a machine
 * that did not answer contributes nothing here and is named by the footer instead.
 */
export function fleetMachineRows(reads: readonly FleetMachineRead[]): AuditLine[] {
  const rows: AuditLine[] = [];
  for (const read of reads) {
    if (!pageAnswered(read)) continue;
    rows.push(...machineCallRows(read.page.answer, read.device.id, label(read.device)));
  }
  return rows;
}

/**
 * The fleet's day, as the machines that answered counted it.
 *
 * Only `loopback` is added: `panel` is the machine's own desktop, `mesh` a peer device, `console`
 * this console's proxying — none of them is a client call the console's audit missed. `more` is any
 * machine's cut scan, and `unread` counts every machine whose direct calls are missing from the
 * number: a failed or `unknown` day among the asked, an offline machine, and one beyond the cap.
 * `null` when no machine answered at all: there is no number to print, only a note.
 */
export type FleetDay = {
  calls: number;
  failed: number;
  more: boolean;
  /** Machines whose direct calls are missing from this number. */
  unread: number;
};

export function fleetDay(reads: readonly FleetMachineRead[], plan: FleetPlan): FleetDay | null {
  return fleetDayDecision(reads, plan);
}

/**
 * The header's note when the fleet's day is not the whole day.
 *
 * **IT NAMES THE MACHINES THE FOOTER DOES NOT (round 13's review).** The footer's subject is the
 * rows a machine's journal gave, and the header's is the day it counted: a machine whose rows were
 * read but whose day failed is missing from the number and absent from the footer, so a bare count
 * here would leave the operator unable to find it. Up to three names, then a count — the footer's
 * own grammar. The note is silent while a read the page started is still out, because "not counted"
 * describes a read that ended — not one that is still running.
 */
export function fleetDayNote(
  reads: readonly FleetMachineRead[],
  plan: FleetPlan
): string | null {
  return fleetDayNoteDecision(reads, plan);
}

/** Whether any asked machine answered for a journal at all: the empty state's grammar. */
export function fleetJournal(reads: readonly FleetMachineRead[]): boolean {
  return reads.some(pageAnswered);
}

/**
 * The footer's line for a fleet window, or `null` when there is nothing to say.
 *
 * Three facts, each only when it is not zero: what the machines' records added; which machines'
 * records were not read and why; and the machines the cap left out. A machine whose read is still
 * in flight is not named — the sentence would say it was not read while the page is reading it.
 */
export function fleetSentence(
  reads: readonly FleetMachineRead[],
  plan: FleetPlan,
  contributed: number
): string | null {
  return fleetSentenceDecision(reads, plan, contributed, FLEET_MACHINES);
}

/**
 * The machine rows the console's window does not already hold.
 *
 * Matched by `trace.call` when both records carry one — two different traces are two calls, whatever
 * their clocks or tools say. The composite key is the fallback for the half that has no trace, and it
 * names the machine. A machine row is also drawn at most once per `(machine, sequence)`: one page
 * read twice, or a repeated row in one page, is one call.
 */
export function fleetContribution(
  consoleLines: AuditLine[],
  machineRows: readonly AuditLine[]
): AuditLine[] {
  return fleetContributionDecision(consoleLines, machineRows);
}

/**
 * The console's rows and the fleet's machine rows, with the same call drawn once.
 *
 * The console's row always wins — it is the richer record, and the one an operator acts on — and
 * the machine rows are inserted in time order so the page's composition still sees one newest-first
 * list.
 */
export function mergeFleetRows(
  consoleLines: AuditLine[],
  machineRows: readonly AuditLine[]
): AuditLine[] {
  const merged = mergeFleetRowsDecision(consoleLines, machineRows);
  // The merge only ever appends the machine's rows, so an unchanged length means it appended
  // none: hand back the caller's own list, which a JSON round trip cannot preserve.
  return merged.length === consoleLines.length ? consoleLines : merged;
}
