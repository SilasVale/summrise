/**
 * Pure view helpers for the Ops timeline. Grouping and counts are always server-computed; these
 * functions only lay the already-grouped events out as rows and window them for the DOM. Nothing
 * here invents a call, re-derives a count from `trace.call`, or sorts raw timestamps across sources.
 *
 * The merge, grouping, empty-key and height-estimate decisions are Rust's (`ops_*` in
 * device/console-logic, via `./logic`); the merge's `localeCompare` id tie-break and the
 * virtualized windowing are Rust's too, with the merge's `localeCompare` id tie-break the
 * one seam decision left. `shortId` below is this sheet's own cut and stays.
 */
import type { OpsEmptyKey, OpsEventView } from "./opsTypes";
import {
  opsEmptyKeyDecision,
  opsGroupEventsDecision,
  opsMergeEventsDecision,
  opsRowHeightDecision,
  opsShortIdDecision,
  opsVirtualWindowDecision,
  opsVirtualWindowHeightsDecision
} from "./logic";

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

/** The seam's copy of the lifecycle rank, for the merge's final comparator pass below. */
function rank(event: OpsEventView): number {
  return event.source_rank ?? LIFECYCLE_RANK[event.lifecycle] ?? 3;
}

/**
 * Dedup by `id`; a late `end` replaces its earlier half in place instead of adding a row.
 * Order is `(source_rank, seq)` with `at_ms` only as a tie-break inside one source.
 *
 * Dedup and the primary order are Rust's; `localeCompare` is ICU collation, a platform
 * service, so this seam finishes the order with the full old comparator as a stable re-sort
 * over the Rust output — identical end order, by the tool-catalogue/network-merge precedent.
 */
export function mergeOpsEvents(events: readonly OpsEventView[]): OpsEventView[] {
  const merged = opsMergeEventsDecision(events) as OpsEventView[];
  return merged.sort((a, b) =>
    rank(a) - rank(b) || a.seq - b.seq || a.at_ms - b.at_ms || a.id.localeCompare(b.id)
  );
}

/** O12: a wire id is not a label. The full id stays in `detail`; the label shows a short form. */
export function shortId(id: string): string {
  return opsShortIdDecision(id);
}

/** session → txn → call → step. Events with no session fold into one collapsed `Unassigned` group. */
export function groupOpsEvents(events: readonly OpsEventView[]): OpsRow[] {
  // Grouping runs in Rust over the merged end order (locale tie-break already applied above).
  return opsGroupEventsDecision(mergeOpsEvents(events)) as OpsRow[];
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
  const window = opsVirtualWindowDecision(rows, scrollTop, viewportHeight, rowHeight, overscan);
  return { start: window.start, end: window.end, total: window.total, rows: rows.slice(window.start, window.end) };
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
  return opsEmptyKeyDecision(input) as OpsEmptyKey | null;
}

/** Conservative first-paint estimates until the real element height has been measured. */
export function estimateOpsRowHeight(row: OpsRow): number {
  return opsRowHeightDecision(row);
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
  const window = opsVirtualWindowHeightsDecision(rows, scrollTop, viewportHeight, heights, overscanPx);
  return {
    start: window.start,
    end: window.end,
    total: window.total,
    rows: rows.slice(window.start, window.end),
    topPx: window.topPx,
    bottomPx: window.bottomPx
  };
}
