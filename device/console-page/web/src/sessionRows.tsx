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
 * The revision covers what a row draws and what can change: its id, kind and start time. The holder
 * is drawn too, but a session's holder never changes for the life of the session, so it stays out of
 * the revision. `goal` is not drawn by a row and stays on the fresh entry in TerminalWorkspace's
 * `sessionsById`, which is what the session card reads, so a stale picker row cannot stale the card.
 */
import { memo, useLayoutEffect, useRef, useState } from "react";
import type { FocusEvent as ReactFocusEvent, UIEvent as ReactUIEvent } from "react";
import { age } from "./age";
import { holderLabel, type SessionListEntry } from "./sessionActivity";
import { isClientOwnedSession } from "./terminalWorkspaceHelpers";
import { useTr } from "./local/locale";

/** No token names known: holder words fall back to the record's short ids. */
const NO_TOKEN_NAMES: ReadonlyMap<string, string> = new Map();

/** A list this long, or shorter, is drawn whole: there is no window to move. */
export const WINDOW_MIN_ROWS = 40;
/** Rows kept drawn on each side of the visible slice, so a small scroll does not blank an edge. */
export const WINDOW_OVERSCAN = 3;
/** The row pitch a window assumes before it has measured one (first paint, jsdom, hidden panel). */
export const ROW_HEIGHT_ESTIMATE = 44;
/** The viewport a window assumes before its container reports a height. */
export const VIEWPORT_ESTIMATE = 320;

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
  now,
  index,
  tokenNames = NO_TOKEN_NAMES
}: {
  entry: SessionListEntry;
  onAttach: SessionAttach;
  showAge?: boolean;
  /** The clock the age line reads, passed only by the modal so the line keeps ticking as it did. */
  now?: number;
  /** Position in the full list, drawn only by the windowed picker so focus can be tracked. */
  index?: number;
  /** The operator's names for token ids, so a token holder is named rather than shortened. */
  tokenNames?: ReadonlyMap<string, string>;
}) {
  const t = useTr();
  const clientOwned = isClientOwnedSession(entry);
  return (
    <li data-row-index={index}>
      <span className="mono">{entry.kind}</span>
      <span className="mono muted">{entry.id}</span>
      {entry.holder && (
        <span className="hint">
          {clientOwned
            ? t(
                `归 ${holderLabel(entry.holder, tokenNames)} 所有；只有所有者才能使用它`,
                `owned by ${holderLabel(entry.holder, tokenNames)}; only its owner can use it`
              )
            : t(
                `归 ${holderLabel(entry.holder, tokenNames)} 所有`,
                `owned by ${holderLabel(entry.holder, tokenNames)}`
              )}
        </span>
      )}
      {showAge && typeof entry.started_at_ms === "number" && (
        <span className="hint">
          {t(
            `打开于 ${age((now ?? Date.now()) - entry.started_at_ms)} 前`,
            `opened ${age((now ?? Date.now()) - entry.started_at_ms)} ago`
          )}
        </span>
      )}
      <button
        type="button"
        className="mini"
        onClick={() => onAttach(entry.id, entry.kind, entry.started_at_ms)}
      >
        {t("连接", "Attach")}
      </button>
    </li>
  );
});

/**
 * The picker for a long list: only the rows in and around the viewport are in the DOM.
 *
 * The window is driven by three browser facts, each measured rather than assumed: the container's
 * height, the row pitch (a row's drawn height, or the distance between two rows when the list's
 * gap is part of it), and the scroll offset. Rows that are not drawn still hold their space through
 * padding on the list, so the scrollbar covers the whole list and the reader can reach every row.
 *
 * Two behaviours need care at this size:
 * - Focus: a focused row must never be unmounted (that drops focus to the document). The window
 *   therefore always contains the focused index, even when a scroll would have moved past it.
 * - Scroll restoration: the device lists newest first, so a poll inserts rows at the top; the row
 *   under the reader is kept at the same offset instead of sliding down with the insert.
 */
function WindowedSessionPicker({
  entries,
  onAttach,
  showAge = false,
  now,
  tokenNames = NO_TOKEN_NAMES
}: {
  entries: readonly SessionListEntry[];
  onAttach: SessionAttach;
  showAge?: boolean;
  now?: number;
  tokenNames?: ReadonlyMap<string, string>;
}) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [scroll, setScroll] = useState({ top: 0, height: 0 });
  const [rowHeight, setRowHeight] = useState(ROW_HEIGHT_ESTIMATE);
  const [focused, setFocused] = useState<number | null>(null);
  const previousEntries = useRef<readonly SessionListEntry[] | null>(null);
  const anchor = useRef<{ id: string; index: number } | null>(null);

  const count = entries.length;
  const viewport = scroll.height || VIEWPORT_ESTIMATE;
  let start = Math.max(0, Math.floor(scroll.top / rowHeight) - WINDOW_OVERSCAN);
  let end = Math.min(count, Math.ceil((scroll.top + viewport) / rowHeight) + WINDOW_OVERSCAN);
  if (focused !== null && focused < count) {
    if (focused < start) start = focused;
    else if (focused >= end) end = Math.min(count, focused + 1);
  }

  // The container's height: read once it exists, then followed as the page changes.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const measure = () => {
      const height = el.clientHeight;
      setScroll((previous) => (height > 0 && previous.height !== height ? { ...previous, height } : previous));
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  // The row pitch: a drawn row's height, or the distance between two drawn rows when the list's
  // gap is part of it. jsdom reports zero for both, and the estimate is kept then.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const rows = el.querySelectorAll<HTMLElement>("[data-row-index]");
    const heights: number[] = [];
    rows.forEach((row) => {
      const height = row.offsetHeight;
      if (height > 0) heights.push(height);
    });
    if (heights.length === 0) return;
    let measured = heights.reduce((sum, height) => sum + height, 0) / heights.length;
    if (rows.length > 1) {
      const pitch = rows[1].offsetTop - rows[0].offsetTop;
      if (pitch > 0) measured = pitch;
    }
    setRowHeight((previous) => (Math.abs(previous - measured) >= 1 ? measured : previous));
  });

  // Scroll restoration: keep the row under the reader at the same offset when rows arrive above it
  // (or leave). The anchor is remembered after every commit, so it is the row last seen at the top.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    const previous = previousEntries.current;
    previousEntries.current = entries;
    if (el && previous !== null && previous !== entries && anchor.current) {
      const held = anchor.current;
      const next = entries.findIndex((row) => row.id === held.id);
      if (next >= 0 && next !== held.index) {
        const top = Math.max(0, el.scrollTop + (next - held.index) * rowHeight);
        el.scrollTop = top;
        setScroll((current) => (current.top === top ? current : { ...current, top }));
      }
    }
    // A row that kept focus across the change corrects the remembered index.
    const active = document.activeElement;
    if (active instanceof HTMLElement) {
      const row = active.closest<HTMLElement>("[data-row-index]");
      if (row) setFocused(Number(row.getAttribute("data-row-index")));
    }
    const top = el?.scrollTop ?? scroll.top;
    const index = Math.min(count - 1, Math.max(0, Math.floor(top / rowHeight)));
    anchor.current = entries[index] ? { id: entries[index].id, index } : null;
  });

  const handleScroll = (event: ReactUIEvent<HTMLDivElement>) => {
    const el = event.currentTarget;
    const height = el.clientHeight;
    setScroll((previous) =>
      previous.top === el.scrollTop && (height === 0 || previous.height === height)
        ? previous
        : { top: el.scrollTop, height: height || previous.height }
    );
  };

  const handleFocus = (event: ReactFocusEvent<HTMLUListElement>) => {
    const row = (event.target as HTMLElement).closest<HTMLElement>("[data-row-index]");
    if (row) setFocused(Number(row.getAttribute("data-row-index")));
  };

  const handleBlur = (event: ReactFocusEvent<HTMLUListElement>) => {
    const next = event.relatedTarget as Node | null;
    if (next && event.currentTarget.contains(next)) return;
    setFocused(null);
  };

  const rows = [];
  for (let index = start; index < end; index += 1) {
    const entry = entries[index];
    rows.push(
      <SessionRow
        key={entry.id}
        index={index}
        entry={entry}
        onAttach={onAttach}
        showAge={showAge}
        now={now}
        tokenNames={tokenNames}
      />
    );
  }
  return (
    <div className="picker-window" ref={scrollRef} onScroll={handleScroll}>
      <ul
        className="picker"
        style={{ paddingTop: start * rowHeight, paddingBottom: Math.max(0, (count - end) * rowHeight) }}
        onFocus={handleFocus}
        onBlur={handleBlur}
      >
        {rows}
      </ul>
    </div>
  );
}

/** The picker list itself, memoized so an unchanged reconciled array skips it whole. */
export const SessionPicker = memo(function SessionPicker({
  entries,
  onAttach,
  showAge = false,
  now,
  tokenNames = NO_TOKEN_NAMES
}: {
  entries: readonly SessionListEntry[];
  onAttach: SessionAttach;
  showAge?: boolean;
  now?: number;
  tokenNames?: ReadonlyMap<string, string>;
}) {
  if (entries.length > WINDOW_MIN_ROWS) {
    return (
      <WindowedSessionPicker
        entries={entries}
        onAttach={onAttach}
        showAge={showAge}
        now={now}
        tokenNames={tokenNames}
      />
    );
  }
  return (
    <ul className="picker">
      {entries.map((entry) => (
        <SessionRow
          key={entry.id}
          entry={entry}
          onAttach={onAttach}
          showAge={showAge}
          now={now}
          tokenNames={tokenNames}
        />
      ))}
    </ul>
  );
});
