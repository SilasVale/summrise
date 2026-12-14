/**
 * The session spine: the record drawn as a session → transaction → call document.
 *
 * The page does not invent this shape and it does not read a call's arguments to find it. Every
 * value here comes from a **row field** the console or the device published — `txn`, `purpose`,
 * `goal`, `receipt`, `actor`, `outcome` — so two rows describing one call cannot group differently
 * on two surfaces, and a purpose is never recovered by guessing from a command line.
 *
 * Reading order is the record's: oldest first. The rail draws it newest first; this module returns
 * the document, not the viewport. A transaction is one group; its header is the purpose (a claim,
 * printed with its author); its body is the rows the device observed; its foot is either the
 * device's receipt or the plain fact that nothing ended it.
 *
 * Rows that carry no transaction (a session boundary, an ungrouped call) stay rows. A row this
 * build cannot classify is **unknown**: it is drawn neutrally and counted, never dropped and never
 * given a meaning the record did not carry.
 *
 * The decisions are Rust (`session_spine_*` in `device/console-logic`, reached through
 * `./logic`): classifying a row, grouping and adopting orphan transactions, goal dividers, the
 * counts, and the header / receipt-parts / drift / group-end sentences. This module keeps the
 * public types and hands the wasm's indexed answer back in terms of the caller's own row objects,
 * so a group still holds the very rows it was built from.
 */
import type { Actor } from "./sessionActivity";
import type { TxnReceipt } from "./liveActivity";
import {
  sessionSpineBuildData,
  sessionSpineDriftData,
  sessionSpineGroupEndData,
  sessionSpineGroupHeaderData,
  sessionSpineIsUnknownRow,
  sessionSpineReceiptPartsData,
} from "./logic";

/** The classes a row can belong to, as the row's own fields answer them. */
export type SpineOutcome =
  | "working"
  | "ok"
  | "failed"
  | "refused"
  | "committed"
  | "aborted"
  | "session"
  | "unknown"
  // The device's honest "result not confirmed": a closed classifiable verdict, not the spine's
  // "cannot place this row" `unknown`. It is drawn neutrally but is a real call outcome.
  | "unknown_result";

/** One row, reduced to the fields the spine reads. */
export type SpineRow = {
  id: string;
  /** When the record wrote it. */
  atMs: number;
  /** Whose words the row carries: a call's caller, or the author of a claim. */
  actor: Actor;
  /**
   * The record's own class of the row, when it published one (`txn.started`, `goal.set`,
   * `call.denied`, …). Absent on older console rows; the fields below then classify it.
   */
  rowKind?: string;
  /** The transaction the row belongs to, from the row itself. */
  txn?: string | null;
  /** The transaction's declared purpose, on its begin (or its receipt's) row. */
  purpose?: string | null;
  /** A goal this row records: the sentence, or `null` when it cleared the goal. */
  goal?: { text: string } | null;
  /** The device's receipt, on the transaction's end row. Its counts are the device's. */
  receipt?: TxnReceipt | null;
  /**
   * What the row says happened, in the closed vocabulary above — or any other string a record
   * published. A value the spine cannot place is what makes the row unknown, so it is kept as the
   * string it was rather than widened to a meaning.
   */
  outcome?: SpineOutcome | string;
  /** The row as the card draws it. Optional: the spine never reads a title to group. */
  title?: string;
  facts?: readonly string[];
  jump?: string;
  /** The card's tone, when a view already assigned one. */
  tone?: "running" | "ok" | "failed" | "unknown" | "session";
};

/** One transaction, as the record describes it. */
export type SpineGroup = {
  /** The transaction's id, when a row names one. */
  txn: string | null;
  /** The caller's declared purpose; `null` when no row in this window retained it. */
  purpose: string | null;
  /** Who declared it: the author printed beside the claim, never an implied "the operator". */
  author: Actor;
  /** `working` until an end row says otherwise; `unrecorded` when no begin was retained. */
  state: "working" | "committed" | "aborted" | "unrecorded";
  /** Whether the record left it open. The page never closes a group on the record's behalf. */
  open: boolean;
  /** Whether the begin row is in this window. */
  beginsHere: boolean;
  /** Whether the end row is in this window. */
  endsHere: boolean;
  startedAtMs: number;
  endedAtMs: number | null;
  /** The goal in effect where the transaction began, when a row carried it. */
  goalAtStart: { text: string } | null;
  /** The rows the device observed under it, oldest first. */
  calls: SpineRow[];
  /** The device's receipt, when the end row carried one. */
  receipt: TxnReceipt | null;
};

/** A divider where the record changed its goal. */
export type SpineDivider = {
  id: string;
  atMs: number;
  /** The goal now in effect; `null` when the record cleared it. */
  goal: { text: string } | null;
  /** Who wrote that goal: a divider carries its author too. */
  author: Actor;
};

/** One entry of the document, in reading order. */
export type SpineEntry =
  | { kind: "txn"; group: SpineGroup }
  | { kind: "goal"; divider: SpineDivider }
  | { kind: "row"; row: SpineRow; neutral: boolean };

/** The document, and what the page may say about it without inventing a total. */
export type SessionSpine = {
  /** Oldest first, as the record wrote it. */
  entries: SpineEntry[];
  groups: SpineGroup[];
  dividers: SpineDivider[];
  /** The goal in effect at the end of this window, or `null` when the record leaves none. */
  goalNow: { text: string } | null;
  counts: {
    /** Rows given to the spine. */
    rows: number;
    /** Call rows in the window (not boundaries, not unknown rows). */
    calls: number;
    groups: number;
    /** Rows this build could not classify. Visible, and counted here. */
    unknown: number;
    /** Groups the record left open. */
    open: number;
  };
};

/** What a group's header says, and whose claim it is. */
export type GroupHeader = {
  purpose: string;
  /**
   * Who declared it, or `null` when no begin row is in this window. An orphan group has no
   * declaration to attribute: the first call's actor is not the author of a purpose the record
   * did not retain, so the page prints no author rather than borrowing one.
   */
  author: string | null;
  authorKind: Actor["kind"] | null;
  owner: "you" | "client" | "session" | "unattributed";
  /** The badge says `claim` only when an author is retained; otherwise it says so. */
  badge: "claim" | "unattributed";
  /** Whose claim it is, in words a tooltip can use. Never "the operator's instruction". */
  claim: string;
  state: SpineGroup["state"];
  open: boolean;
};

/**
 * Build the session's document from the rows it has.
 *
 * Nothing is manufactured: a transaction whose begin row is outside the window is an orphan group
 * that says so; a group with no end row is open and says no end was recorded; a receipt's totals
 * are printed beside the window's own count, never instead of it.
 */
export function buildSessionSpine(rows: readonly SpineRow[]): SessionSpine {
  const data = sessionSpineBuildData(rows);
  const groups: SpineGroup[] = data.groups.map((group) => ({
    txn: group.txn,
    purpose: group.purpose,
    author: group.author,
    state: group.state,
    open: group.open,
    beginsHere: group.beginsHere,
    endsHere: group.endsHere,
    startedAtMs: group.startedAtMs,
    endedAtMs: group.endedAtMs,
    goalAtStart: group.goalAtStart,
    calls: group.callRows.map((index) => rows[index]),
    receipt: group.receipt as TxnReceipt | null
  }));
  const dividers: SpineDivider[] = data.dividers.map((divider) => ({
    id: divider.id,
    atMs: divider.atMs,
    goal: divider.goal,
    author: divider.author
  }));
  const entries: SpineEntry[] = data.entries.map((entry) =>
    entry.kind === "txn"
      ? { kind: "txn", group: groups[entry.group] }
      : entry.kind === "goal"
        ? { kind: "goal", divider: dividers[entry.divider] }
        : { kind: "row", row: rows[entry.row], neutral: entry.neutral }
  );
  return { entries, groups, dividers, goalNow: data.goalNow, counts: data.counts };
}

/** Whether the spine cannot place this row, so a surface draws it neutrally. */
export function isUnknownRow(row: SpineRow): boolean {
  return sessionSpineIsUnknownRow(row);
}

/**
 * What a group's header says.
 *
 * The purpose is the caller's claim and is printed with its author. The badge is `claim` only when
 * the begin row — and so the author — is in this window. An orphan group's first call is not its
 * declaration: the actor who happened to make that call is never printed as "by" the purpose, and
 * the badge says no author was retained. Nothing here may call the purpose the operator's
 * instruction: a client's sentence is the client's.
 */
export function groupHeader(group: SpineGroup): GroupHeader {
  return sessionSpineGroupHeaderData(group);
}

/** What a receipt declares and what it observed, both from the receipt the device sent. */
export type ReceiptParts = {
  /** The state word the transaction ended on. */
  declared: string;
  /** The calls, failures, refusals and duration the device observed, in its own words. */
  observed: string;
};

/**
 * The receipt's two parts: the declaration and the observation.
 *
 * Both come from the receipt, never from the page's view of the window: a window that holds two of
 * the receipt's nine calls must not pass its own count off as the transaction's total. `null` means
 * the record retained no receipt to split.
 */
export function receiptParts(group: SpineGroup): ReceiptParts | null {
  return sessionSpineReceiptPartsData(group);
}

/**
 * The one drift rule: the declared ending against the calls the device observed.
 *
 * `null` is the normal case — a clean commit, a working transaction, an abort over a failure or a
 * refusal, and a receipt this window no longer holds. The sentence names the ending and counts only
 * the side that disagrees. It is arithmetic over the receipt, so it reads no purpose, no reason and
 * no goal: those are text the author wrote, and a purpose is a claim, not evidence.
 *
 * This mirrors the Rust rule in `device/device/src/activity.rs` exactly; the two test suites carry
 * the same fixtures, so a language that drifts from the other fails.
 */
export function drift(group: SpineGroup): string | null {
  return sessionSpineDriftData(group);
}

/**
 * The sentence under a group: what this window holds, and what the device said about the whole
 * transaction.
 *
 * The two figures are never added or averaged. A window with two of the receipt's nine calls says
 * "2 calls in this window · receipt: 9 calls", because the page can count only what it can see and
 * the device's totals are the device's. An open group says **no end recorded** and is never closed
 * here; a group whose receipt was not retained says so instead of implying a total.
 */
export function groupEnd(group: SpineGroup): { open: boolean; sentence: string } {
  return sessionSpineGroupEndData(group);
}
