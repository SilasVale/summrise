/**
 * One session's slice of the console's live activity.
 *
 * The console's live feed is machine-wide: a `/events` snapshot is the newest lines for every
 * machine. A running call is announced with the same bounded arguments as its finished row — the
 * proxy's `started` frame carries `evidence` — so a running call can be scoped by
 * `evidence.session` too. A finished call joins a session the same way; the machine's own
 * `session.opened`/`session.closed` rows carry their session in `session`. A call that names no
 * session, including every snapshot row read back from the audit file (which keeps no session or
 * evidence), is **withheld and counted**, never attributed to the active tab, because the record
 * cannot prove it belongs there.
 *
 * The feed is capped at the page's live window and keeps no per-session history. This module draws
 * only the lines it is given: an absent older call is absent, not invented. The rail's footer says
 * so; the data layer must not quietly fill the gap.
 *
 * A row is a fact, not a progress bar. The console never measures a running call's percentage or
 * output, so the only running fact is that it is running; a finished call's rows come from its
 * bounded evidence and the sentence the console wrote.
 *
 * The decisions are Rust (`session_activity_*` in `device/console-logic`, reached through
 * `./logic`): the session a row names, the actor a record proves, the row's tone and outcome, a
 * holder's label, and the whole rail derivation — scoping, typed-write coalescing and running rows.
 * What stays here is the types and the page's write-burst bound.
 */
import type { LiveLine, StartedCall, TxnReceipt } from "./liveActivity";
import type { SpineOutcome } from "./sessionSpine";
import { WRITE_BURST_MS } from "./terminalInput";
import {
  sessionActivityActor,
  sessionActivityDerive,
  sessionActivityHolderLabel,
  sessionActivityOutcome,
  sessionActivitySessionOf,
  sessionActivityTone,
  sessionActivityWriteActorKey
} from "./logic";

/**
 * Who a row belongs to, in the record's own terms.
 *
 * `caller` is the console's fact — `console` or a client — and it is not a claim about a person or
 * a model. A token names the credential a client presented; it is the best label the page has, and
 * the tooltip says what it is not. `Session` is the machine's own session opcode, not a call.
 */
export type Actor = {
  label: string;
  kind: "you" | "client" | "session" | "unknown";
  title: string;
};

/** One row the rail can draw; `facts` are the record's own strings, never a sentence invented here. */
export type SessionRow = {
  /** Stable within one list; a coalesced typed line keeps the id of its first write. */
  id: string;
  /** The console's clock for the newest fact in the row. */
  atMs: number;
  actor: Actor;
  /** `unknown` is the device's honest "not confirmed" verdict — neutral, never ok and never failed. */
  tone: "running" | "ok" | "failed" | "unknown" | "session";
  title: string;
  facts: string[];
  /** The text to search the active xterm for; only a finished write with typed input has one. */
  jump?: string;
  /**
   * The record's own class of the row, when it published one. The spine reads it first; the fields
   * below are the fallback an older console row carries.
   */
  rowKind?: string;
  /** The transaction the row belongs to, from the row itself. */
  txn?: string | null;
  /** The transaction's declared purpose, on a begin row. */
  purpose?: string | null;
  /** A goal this row records: the sentence, or `null` when it cleared the goal. */
  goal?: { text: string } | null;
  /** The device's receipt, on a transaction's end row. */
  receipt?: TxnReceipt | null;
  /** What the row says happened, in the spine's closed vocabulary. */
  outcome: SpineOutcome;
};

/**
 * The session a row names: its own `session` field first (a session event's payload is the
 * authority), then the call's `evidence.session`.
 *
 * An empty string is missing, not a session named `""`: the console writes no empty id, and a row
 * that carried one must be withheld like any other sessionless row.
 */
export function sessionOf(v: {
  session?: string;
  evidence?: Record<string, unknown>;
}): string | null {
  return sessionActivitySessionOf(v);
}

/**
 * The actor a call's record proves.
 *
 * `caller: "console"` is the operator's own page, so the row says **You**; `caller: "client"` is a
 * client, named by its token when the page knows it and its short id when it does not. Absent means
 * the record cannot say, and the row says **Unattributed** rather than guessing a side. No label or
 * tooltip claims an AI: a token is not proof of a person or a model.
 */
export function actorOf(
  line: Pick<LiveLine, "caller" | "token_id">,
  names: ReadonlyMap<string, string>
): Actor {
  return sessionActivityActor(line, names);
}

/** A finished row's tone: the machine's own session event, the device's verdict, or an answer. */
export function toneOf(line: LiveLine): SessionRow["tone"] {
  return sessionActivityTone(line);
}

/**
 * What a row says happened, in the spine's closed vocabulary.
 *
 * The device's verdict is read first so the audit and the activity name one result the same way.
 * After that the published row kind wins. An older console row carries no kind, so the tool it
 * names is the one fact left: the transaction's own tools answer their declaration, and everything
 * else is the call's own outcome. A kind this build cannot place is `unknown`, which the rail draws
 * neutrally and counts.
 */
export function outcomeOf(line: LiveLine): SpineOutcome {
  return sessionActivityOutcome(line);
}

/**
 * The actor identity two writes must share to be one typed line.
 *
 * Only proven identities coalesce: the console has one actor, and a client is its token. A row with
 * no caller, or a client with no token record, has no identity to compare — joining two of them
 * would draw one line for two actors the record cannot tell apart.
 *
 * Exported because the session card's last-input line joins by the same proof. The rail and the card
 * must agree on what "one actor" means, or the same two writes would be one line in one place and
 * two in the other.
 */
export function writeActorKey(line: Pick<LiveLine, "caller" | "token_id">): string | null {
  return sessionActivityWriteActorKey(line);
}

/**
 * The rows for one active device and session, newest first, and how many sessionless calls on that
 * device were withheld.
 *
 * A line from another machine or another session is not this session's business — it is neither
 * drawn nor counted. A sessionless call on the active machine is a hole the rail cannot place; it
 * is counted so the page can say so, and never attributed. An empty list yields no rows: the
 * console has no per-session history, and this module will not manufacture one.
 *
 * The scoping, the typed-write coalescing, the row derivation and the running rows are Rust
 * (`session_activity_derive_json`); this keeps the types and the page's write-burst bound.
 */
export function sessionActivity(
  lines: readonly LiveLine[],
  running: readonly StartedCall[],
  deviceId: string,
  session: string,
  names: ReadonlyMap<string, string>
): { rows: SessionRow[]; withheld: number } {
  const data = sessionActivityDerive(lines, running, deviceId, session, names, WRITE_BURST_MS);
  // The wasm answers the caller's own row fields; the receipt is the one type it cannot name.
  return { rows: data.rows as SessionRow[], withheld: data.withheld };
}

/**
 * A door as `terminal.list` names it: the holder that opened the session, or wrote its goal.
 *
 * It is attribution, not identity. The device writes `{kind, token_id}`; this page prints a label
 * and never treats the label as a person or a model.
 */
export type SessionHolder = {
  kind?: string;
  token_id?: string | null;
};

/** A session's goal, as `terminal.list` answers it. */
export type SessionGoal = {
  text: string;
  by?: SessionHolder;
  at_ms?: number;
};

/**
 * One row of `terminal.list`, reduced to the fields the session card reads.
 *
 * `goal` is optional **and the key's presence is the fact**: an absent key is a device that does not
 * answer a goal, an explicit `null` is a device that says the session has none. The page must not
 * turn one into the other.
 */
export type SessionListEntry = {
  id: string;
  kind: string;
  started_at_ms?: number;
  holder?: SessionHolder;
  goal?: SessionGoal | null;
};

/**
 * A door in words a person reads beside a goal, never proof of a person or a model.
 *
 * `names` is the operator's own naming of token ids, so a client's goal is attributed to the token
 * the operator knows rather than to a guess.
 */
export function holderLabel(
  holder: SessionHolder | undefined,
  names: ReadonlyMap<string, string>
): string {
  return sessionActivityHolderLabel(holder, names);
}
