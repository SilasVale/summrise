/**
 * The session picker's rows: the device's list drawn without rebuilding rows that did not change.
 *
 * A poll replaces the whole list in state even when its content is the same, and the poll toggles
 * `listing` around the read, so the parent renders twice per poll. At 371+ rows that is 742 row
 * renders for an answer that changed nothing. Two steps stop it:
 *
 * - `reconcileSessionRows` keys a row by its id and revision and hands back the previous entry object
 *   when those match. A full-list answer (new objects every time) therefore still yields the same row
 *   props, and an unchanged answer yields the very same array.
 * - `SessionPicker` and `SessionRow` are memoized, so React skips a row whose props are equal by
 *   identity. Only a row whose revision changed gets a new object and renders again.
 *
 * The revision covers what a row draws: its id, kind and start time. Fields the row does not draw
 * (`holder`, `goal`) stay on the fresh entry in TerminalWorkspace's `sessionsById`, which is what the
 * session card reads, so a stale picker row cannot stale the card.
 */
import { memo } from "react";
import { age } from "./age";
import type { SessionListEntry } from "./sessionActivity";

/** The fields a picker row draws. Two entries with the same revision render the same row. */
export function sessionRowRev(entry: SessionListEntry): string {
  return `${entry.id}\u0000${entry.kind}\u0000${entry.started_at_ms ?? ""}`;
}

/**
 * Keep the previous entry object for every row whose id+revision is unchanged.
 *
 * The next list's order wins (the device's list is sorted newest first); a removed row simply has
 * no match and disappears. When every row matches in place, the previous array itself is returned,
 * so callers can treat identity as "nothing changed".
 */
export function reconcileSessionRows(
  previous: readonly SessionListEntry[],
  next: readonly SessionListEntry[]
): SessionListEntry[] {
  if (previous.length === 0) return next.length === 0 ? (previous as SessionListEntry[]) : [...next];
  const held = new Map<string, SessionListEntry>();
  for (const row of previous) held.set(sessionRowRev(row), row);
  const rows = next.map((row) => held.get(sessionRowRev(row)) ?? row);
  const same = rows.length === previous.length && rows.every((row, index) => row === previous[index]);
  return same ? (previous as SessionListEntry[]) : rows;
}

export type SessionAttach = (session: string, kind: string, startedAtMs?: number) => void;

/** One session as a picker row. Memoized: a poll that changed nothing must not run this. */
export const SessionRow = memo(function SessionRow({
  entry,
  onAttach,
  showAge = false,
  now
}: {
  entry: SessionListEntry;
  onAttach: SessionAttach;
  showAge?: boolean;
  /** The clock the age line reads, passed only by the modal so the line keeps ticking as it did. */
  now?: number;
}) {
  return (
    <li>
      <span className="mono">{entry.kind}</span>
      <span className="mono muted">{entry.id}</span>
      {showAge && typeof entry.started_at_ms === "number" && (
        <span className="hint">opened {age((now ?? Date.now()) - entry.started_at_ms)} ago</span>
      )}
      <button
        type="button"
        className="mini"
        onClick={() => onAttach(entry.id, entry.kind, entry.started_at_ms)}
      >
        Attach
      </button>
    </li>
  );
});

/** The picker list itself, memoized so an unchanged reconciled array skips it whole. */
export const SessionPicker = memo(function SessionPicker({
  entries,
  onAttach,
  showAge = false,
  now
}: {
  entries: readonly SessionListEntry[];
  onAttach: SessionAttach;
  showAge?: boolean;
  now?: number;
}) {
  return (
    <ul className="picker">
      {entries.map((entry) => (
        <SessionRow key={entry.id} entry={entry} onAttach={onAttach} showAge={showAge} now={now} />
      ))}
    </ul>
  );
});
