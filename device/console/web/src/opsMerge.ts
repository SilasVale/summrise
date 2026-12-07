/**
 * Pure view helpers for the Ops timeline. Grouping and counts are always server-computed; these
 * functions only lay the already-grouped events out as rows and window them for the DOM. Nothing
 * here invents a call, re-derives a count from `trace.call`, or sorts raw timestamps across sources.
 */
import type { OpsEmptyKey, OpsEventView } from "./opsTypes";

export interface OpsRow {
  key: string;
  level: 0 | 1 | 2 | 3;
  kind: "session" | "txn" | "call" | "step";
  label: string;
  /** The full wire id behind a shortened label, for the row's title. */
  detail?: string;
  event?: OpsEventView;
}

const LIFECYCLE_RANK: Record<string, number> = { recorded: 0, relayed: 1, reported: 2 };

function rank(event: OpsEventView): number {
  return event.source_rank ?? LIFECYCLE_RANK[event.lifecycle] ?? 3;
}

/**
 * Dedup by `id`; a late `end` replaces its earlier half in place instead of adding a row.
 * Order is `(source_rank, seq)` with `at_ms` only as a tie-break inside one source.
 */
export function mergeOpsEvents(events: readonly OpsEventView[]): OpsEventView[] {
  const byId = new Map<string, OpsEventView>();
  for (const event of events) {
    const previous = byId.get(event.id);
    if (!previous || (event.end_seq ?? event.seq) >= (previous.end_seq ?? previous.seq)) {
      byId.set(event.id, event);
    }
  }
  return [...byId.values()].sort((a, b) =>
    rank(a) - rank(b) || a.seq - b.seq || a.at_ms - b.at_ms || a.id.localeCompare(b.id)
  );
}

const UNASSIGNED = "Unassigned";

/** O12: a wire id is not a label. The full id stays in `detail`; the label shows a short form. */
export function shortId(id: string): string {
  return id.length <= 12 ? id : `${id.slice(0, 8)}…`;
}

/** session → txn → call → step. Events with no session fold into one collapsed `Unassigned` group. */
export function groupOpsEvents(events: readonly OpsEventView[]): OpsRow[] {
  const rows: OpsRow[] = [];
  const sessions = new Map<string, Map<string, Map<string, OpsEventView[]>>>();
  for (const event of mergeOpsEvents(events)) {
    const session = event.session || UNASSIGNED;
    // Empty string means "not recorded"; it is never printed as a raw placeholder.
    const txn = event.txn || "";
    const call = event.call || "";
    if (!sessions.has(session)) sessions.set(session, new Map());
    const txns = sessions.get(session)!;
    if (!txns.has(txn)) txns.set(txn, new Map());
    const calls = txns.get(txn)!;
    if (!calls.has(call)) calls.set(call, []);
    calls.get(call)!.push(event);
  }
  for (const [session, txns] of sessions) {
    rows.push({
      key: `s:${session}`, level: 0, kind: "session",
      label: session === UNASSIGNED ? UNASSIGNED : `Session ${shortId(session)}`,
      detail: session === UNASSIGNED ? undefined : session
    });
    for (const [txn, calls] of txns) {
      rows.push({
        key: `t:${session}:${txn}`, level: 1, kind: "txn",
        label: txn ? `Transaction ${shortId(txn)}` : "No transaction",
        detail: txn || undefined
      });
      for (const [call, steps] of calls) {
        rows.push({
          key: `c:${session}:${txn}:${call}`, level: 2, kind: "call",
          label: call ? `Call ${shortId(call)}` : "No call",
          detail: call || undefined
        });
        for (const event of steps) {
          rows.push({ key: `e:${event.id}`, level: 3, kind: "step", label: event.ui_card, event });
        }
      }
    }
  }
  return rows;
}

export interface OpsVirtualWindow {
  start: number;
  end: number;
  total: number;
  rows: OpsRow[];
  /** Accumulated measured height above `start` / below `end`, used as scroll spacers. */
  topPx?: number;
  bottomPx?: number;
}

/** Windowed rendering: only the visible rows plus overscan are ever mounted. */
export function virtualizeOpsRows(
  rows: readonly OpsRow[],
  scrollTop: number,
  viewportHeight: number,
  rowHeight = 28,
  overscan = 6
): OpsVirtualWindow {
  const safeRow = rowHeight > 0 ? rowHeight : 28;
  const top = Math.max(0, scrollTop);
  const start = Math.max(0, Math.floor(top / safeRow) - overscan);
  const visible = Math.ceil(Math.max(0, viewportHeight) / safeRow) + overscan * 2;
  const end = Math.min(rows.length, start + visible);
  return { start, end, total: rows.length, rows: rows.slice(start, end) };
}

export interface OpsEmptyInput {
  readable: boolean;
  sessions: number;
  calls: number;
  reportedOnly: boolean;
  capReached: boolean;
  filterActive: boolean;
  managedChrome: boolean;
}

/** Closed 7-key selection. Returns `null` when there is real content to show. */
export function selectOpsEmptyKey(input: OpsEmptyInput): OpsEmptyKey | null {
  if (!input.readable) return "E3";
  if (input.sessions === 0) return "E7";
  if (input.filterActive && input.calls === 0) return "E5";
  if (input.calls === 0 && input.reportedOnly) return "E2";
  if (input.calls === 0) return "E1";
  if (!input.managedChrome) return "E6";
  if (input.capReached) return "E4";
  return null;
}

/** Conservative first-paint estimates until the real element height has been measured. */
export function estimateOpsRowHeight(row: OpsRow): number {
  if (row.kind === "step") return 96;
  return row.level === 0 ? 30 : 24;
}

export type OpsRowHeights = Readonly<Record<string, number | undefined>>;

/**
 * Variable-height windowing. Real heights (measured by Timeline through a ResizeObserver) replace
 * the estimates; offsets are accumulated from those heights, so an expanded card or a wrapped
 * summary shifts every later row instead of being clipped by a fixed 28 px assumption.
 * `overscanPx` is a pixel budget, not a row count.
 */
export function virtualizeOpsRowsByHeights(
  rows: readonly OpsRow[],
  scrollTop: number,
  viewportHeight: number,
  heights: OpsRowHeights,
  overscanPx = 240
): OpsVirtualWindow {
  const offsets: number[] = [0];
  for (let i = 0; i < rows.length; i += 1) {
    const measured = heights[rows[i].key];
    const height = measured && measured > 0 ? measured : estimateOpsRowHeight(rows[i]);
    offsets.push(offsets[i] + height);
  }
  const total = offsets[rows.length] ?? 0;
  const top = Math.max(0, scrollTop - overscanPx);
  const bottom = Math.min(total, scrollTop + Math.max(0, viewportHeight) + overscanPx);
  let start = 0;
  while (start < rows.length && offsets[start + 1] <= top) start += 1;
  let end = start;
  while (end < rows.length && offsets[end] < bottom) end += 1;
  return {
    start,
    end,
    total: rows.length,
    rows: rows.slice(start, end),
    topPx: offsets[start],
    bottomPx: Math.max(0, total - offsets[end])
  };
}
