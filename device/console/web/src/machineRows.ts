import type { AuditLine, MachineReadAnswer, MachineRow } from "./api";
import {
  machineCallRowsDecision,
  machineContributionDecision,
  machineCountsDecision,
  machineMergeRowsDecision,
  machineRecordSentenceDecision,
  machineRowLinesDecision,
  machineSentenceDecision,
  type MachineRowPairData
} from "./logic";

/**
 * **THE MACHINE'S OWN RECORD ON THE PAGE (round 8).**
 *
 * A call the console proxied is written twice: the console's audit line and the machine's journal
 * pair. But a call that never came through the proxy — the machine's own panel, a mesh peer, a
 * direct loopback client — is written *only* in the machine's journal. Activity draws it from the
 * live relay while the tab is open, and after a reload it is gone, because the console never had it.
 *
 * `GET /journal/read` asks the machine for a bounded window of its own summary rows. This module
 * turns that window into rows the timeline already knows how to draw, and merges them with the
 * console's rows without letting the same call appear twice.
 *
 * The rules are the ones the round's plan pinned, and each is a test:
 *
 * 1. **Only a call's outcome is a row.** `call.finished` / `call.denied` are work; `call.started`,
 *    `session.*`, `plugin.*` and `device.started` are not, because one call is one row and the
 *    Device tab's strip already shows the machine's session and plugin facts.
 * 2. **A machine row reads like the console's row for the same call** — same kind, status, tool,
 *    trace and sentence — so one call reads one way whichever record drew it.
 * 3. **The door is the caller.** A machine row has no console `caller`; the journal's own `door` is
 *    the word the timeline shows where a console row shows `console`. `machine_seq` carries the
 *    row's `seq` for the opened record. **Only a door the console does not own is drawn**
 *    (`panel`, `mesh`, `loopback`): a `console` row is a call the console proxied, and the console's
 *    own record is its authority — it either wrote an audit line (the row is already drawn, and the
 *    join marks it when the machine's copy rotates) or it wrote none because the call was the
 *    console's own read of the machine, which is the page's bookkeeping, not the operator's work.
 * 4. **A console row wins a duplicate.** The machine's journal holds every proxied call too, and the
 *    console's row is the richer one (caller, token, `ms`, evidence). A machine row is dropped when
 *    a console row for the same call exists: matched **by `trace.call`** when both have one, and
 *    otherwise by the composite key the live merge already uses.
 */

/**
 * How many of the machine's newest rows one read asks for.
 *
 * The device refuses more (the console states the same bound before relaying), and this is the window
 * the page draws: a page shows a day's worth of calls, not a machine's whole history. A journal that
 * holds more says `more: true`, which is a fact the page does not have to draw to be honest about.
 */
export const MACHINE_ROWS = 200;

/**
 * What a `journal.read` asked of the console is doing.
 *
 * `idle` is a fleet window or no machine at all: nothing is asked, and the page says nothing. A read
 * that failed is not `idle` — its rows are empty for the same reason a `503` is not an empty audit.
 */
export type MachineReadState = "idle" | "reading" | "read" | "failed";

/** The facts the footer's one line is made of. */
export type MachineCounts = {
  /** How many rows on the page came from the machine's journal alone. */
  contributed: number;
  /** The read's own state: silence for `idle`, a reason for `failed`. */
  state: MachineReadState;
  /** True when the machine answered that it does not offer `journal.read` (or the answer was unusable). */
  unknown: boolean;
  /** A retained row older than the oldest fetched exists. */
  more: boolean;
  /** An older page was asked for: the session is deeper than the newest page. */
  paged: boolean;
  /** One older page is on the wire. */
  readingOlder: boolean;
  /** The console's sentence for a failed older page, or null. */
  olderError: string | null;
  /**
   * True when the machine keeps a journal and answered for it.
   *
   * A `journal: false` machine is a fact, not a failure, but it is also not a record the page read:
   * the empty state must not say a direct call "is read from that machine's journal" there.
   */
  journal: boolean;
  /** The console's sentence for a failed read, already in the page's voice. */
  error: string | null;
};

/** The counts of a window nothing was asked about. */
export const EMPTY_MACHINE: MachineCounts = {
  contributed: 0,
  state: "idle",
  unknown: false,
  journal: false,
  error: null,
  more: false,
  paged: false,
  readingOlder: false,
  olderError: null
};

/**
 * The machine's window as rows, or `[]` when the window says nothing can be drawn.
 *
 * An `unknown` answer and a machine with no journal draw nothing — but they are not silence, which is
 * why the caller also keeps the answer's reason: the footer states the read that did not happen.
 * A `journal: false` machine is not an error, just a machine whose build keeps no journal.
 */
export function machineCallRows(
  answer: MachineReadAnswer | null,
  deviceId: string,
  deviceName: string
): AuditLine[] {
  const rows = answer?.rows ?? [];
  return machineCallRowsDecision<AuditLine>(
    answer,
    parsedRows(rows),
    deviceId,
    deviceName,
    Date.now()
  );
}

/**
 * The drawable rows of a list of summaries, in the order given.
 *
 * The hook keeps the summaries (one per sequence) and builds those into lines at render, so a page
 * can add older summaries without rebuilding the newest page's lines twice.
 */
export function machineRowLines(
  rows: readonly MachineRow[],
  deviceId: string,
  deviceName: string
): AuditLine[] {
  return machineRowLinesDecision<AuditLine>(parsedRows(rows), deviceId, deviceName, Date.now());
}

/**
 * The rows prepared for the seam: each summary with its parsed moment, or null when `Date.parse`
 * cannot read it. The parse is the platform conversion; which moment to use stays a Rust decision.
 */
function parsedRows(rows: readonly MachineRow[]): MachineRowPairData[] {
  return rows.map((row) => {
    const parsed = Date.parse(row.ts);
    return { row, tsMs: Number.isFinite(parsed) ? parsed : null };
  });
}

/**
 * The console's rows and the machine's, with the same call drawn once.
 *
 * The console's row always wins when both records hold a call: it is the richer one, and it is the
 * record an operator acts on. The machine's rows keep their own order and are inserted in time order,
 * so the page's composition (`groupDays`, stretches) still sees one newest-first list.
 */
/**
 * The machine rows this window does not already hold.
 *
 * The merge's filter, named: App needs the contribution itself (to count the client calls only the
 * machine recorded), and `mergeMachineRows` needs it to know what to draw. One filter, so the count
 * and the rows cannot disagree.
 */
export function machineContribution(
  consoleLines: AuditLine[],
  machineRows: readonly AuditLine[]
): AuditLine[] {
  return machineContributionDecision<AuditLine>(consoleLines, machineRows);
}

export function mergeMachineRows(
  consoleLines: AuditLine[],
  machineRows: readonly AuditLine[]
): AuditLine[] {
  const merged = machineMergeRowsDecision<AuditLine>(consoleLines, machineRows);
  // The merge only ever appends the machine's rows, so an unchanged length means it appended
  // none: hand back the caller's own list, which a JSON round trip cannot preserve.
  return merged.length === consoleLines.length ? consoleLines : merged;
}

/** The footer's counts, from the read and how many of its rows the merge kept. */
export function machineCounts(
  read: {
    state: MachineReadState;
    error: string | null;
    answer: MachineReadAnswer | null;
    /** The paging facts; absent when the caller predates them (the first page's tests). */
    more?: boolean;
    paged?: boolean;
    readingOlder?: boolean;
    olderError?: string | null;
  },
  contributed: number
): MachineCounts {
  return machineCountsDecision(read, contributed);
}

/**
 * The line under the timeline, or `null` when there is nothing to say.
 *
 * Silence is right for a window whose calls the console's own record already holds: the read worked
 * and needed no sentence. A read that did not happen gets one — an `unknown` answer says the machine
 * does not offer it, a failed read says the console's reason — because an empty journal and a journal
 * nobody could read are different facts, and the page must not let the first be mistaken for the second.
 */
export function machineSentence(counts: MachineCounts): string | null {
  return machineSentenceDecision(counts);
}

/**
 * What the opened record says about a row only the machine holds, or `null` for any other row.
 *
 * The door is the sentence's second half because it is the fact that explains the missing console
 * line: a call the panel made never had one to write.
 */
export function machineRecordSentence(row: AuditLine): string | null {
  return machineRecordSentenceDecision(row);
}
