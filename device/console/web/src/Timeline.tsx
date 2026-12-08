/**
 * Virtualized session → txn → call → step timeline. Group rows and counts are server-supplied;
 * the DOM only windows them. Row heights come from measurement (ResizeObserver), not a fixed pitch:
 * an expanded card or a wrapped 390 summary changes the offsets of every row after it.
 * One playhead sentence; no per-card aria-live and no `aria-current`.
 */
import { useCallback, useEffect, useReducer, useRef, useState, type KeyboardEvent } from "react";
import { TypedCard } from "./TypedCard";
import { virtualizeOpsRowsByHeights, type OpsRow, type OpsRowHeights } from "./opsMerge";
import type { OpsDecision, OpsEventView, OpsGroupCounts, OpsTakeoverRequest } from "./opsTypes";

/**
 * O9: the Unassigned group printed the server cap as if it were its own event count. The server
 * gives no count for that group, so count the step rows actually grouped under it.
 */
function unassignedSteps(rows: readonly OpsRow[]): number {
  let inside = false;
  let count = 0;
  for (const row of rows) {
    if (row.kind === "session") { inside = row.label === "Unassigned"; continue; }
    if (inside && row.kind === "step") count += 1;
  }
  return count;
}

export function Timeline({
  rows,
  counts,
  expandedIds,
  onToggleCard,
  onOpenFrame,
  onDecision,
  activeFrameId,
  pausedMessage,
  onJumpToNow,
  next,
  more = false,
  decisionPending,
  onTakeover,
  takeoverWired = false,
  m1Mounted = false,
  availableFrameIds,
  capReached = false
}: {
  rows: readonly OpsRow[];
  counts?: OpsGroupCounts;
  expandedIds: ReadonlySet<string>;
  onToggleCard?: (id: string) => void;
  onOpenFrame?: (event: OpsEventView) => void;
  onDecision?: (requestId: string, value: OpsDecision) => void;
  activeFrameId?: string;
  pausedMessage?: string;
  onJumpToNow?: () => void;
  next?: string | null;
  more?: boolean;
  decisionPending?: ReadonlySet<string>;
  onTakeover?: (request: OpsTakeoverRequest) => void;
  takeoverWired?: boolean;
  /** M1 flag-only mount; default false preserves the legacy timeline DOM. */
  m1Mounted?: boolean;
  availableFrameIds?: readonly string[] | ReadonlySet<string>;
  /** True only when the server says the retained cap was hit; the tail then names it (O8). */
  capReached?: boolean;
}) {
  const scroller = useRef<HTMLDivElement>(null);
  const heights = useRef<OpsRowHeights>({});
  const [, remeasured] = useReducer((n: number) => n + 1, 0);
  const [scrollTop, setScrollTop] = useState(0);
  const [height, setHeight] = useState(0);
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());

  // A collapsed group hides its descendants until the next row at the same or a shallower level.
  const visibleRows = (() => {
    const out: OpsRow[] = [];
    let hideLevel: number | null = null;
    for (const row of rows) {
      if (hideLevel !== null) {
        if (row.level > hideLevel) continue;
        hideLevel = null;
      }
      out.push(row);
      if (row.kind !== "step" && collapsed.has(row.key)) hideLevel = row.level;
    }
    return out;
  })();

  const measure = useCallback(() => {
    const root = scroller.current;
    if (!root) return;
    let changed = false;
    root.querySelectorAll<HTMLElement>("[data-row-key]").forEach((element) => {
      const key = element.dataset.rowKey;
      if (!key) return;
      const box = element.getBoundingClientRect();
      const measuredHeight = box.height || element.offsetHeight;
      if (measuredHeight > 0 && Math.abs((heights.current[key] ?? 0) - measuredHeight) > 1) {
        heights.current = { ...heights.current, [key]: measuredHeight };
        changed = true;
      }
    });
    if (changed) remeasured();
  }, []);

  useEffect(() => {
    measure();
    const root = scroller.current;
    if (!root || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    root.querySelectorAll<HTMLElement>("[data-row-key]").forEach((element) => observer.observe(element));
    return () => observer.disconnect();
  }, [measure, visibleRows, expandedIds, decisionPending]);

  const measuredViewport = scroller.current?.clientHeight || height || 800;
  const visibleWindow = virtualizeOpsRowsByHeights(visibleRows, scrollTop, measuredViewport, heights.current);
  const unassignedCount = unassignedSteps(rows);

  const toggleGroup = (key: string) => setCollapsed((previous) => {
    const next = new Set(previous);
    if (next.has(key)) next.delete(key); else next.add(key);
    return next;
  });

  const moveFocus = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    const root = scroller.current;
    if (!root) return;
    const focusable = [...root.querySelectorAll<HTMLElement>(".ops-card-toggle, .ops-group-toggle, .ops-frame-link")];
    const index = focusable.indexOf(document.activeElement as HTMLElement);
    const next = index + (event.key === "ArrowDown" ? 1 : -1);
    if (next >= 0 && next < focusable.length) {
      event.preventDefault();
      focusable[next].focus();
    }
  };

  return (
    <section className="ops-timeline" aria-label="Ops timeline">
      <div className="ops-playhead">
        <span className="ops-playhead-now">Now · {counts?.steps ?? 0} steps</span>
        <span className="ops-playhead-line" aria-hidden="true" />
        {pausedMessage && (
          <span className="ops-playhead-paused">
            {pausedMessage} <button type="button" onClick={() => onJumpToNow?.()}>Jump to now</button>
          </span>
        )}
      </div>
      <div className="ops-timeline-scroll" ref={scroller} tabIndex={0} role="group"
        aria-label="Timeline rows; use arrow keys to move"
        data-virtual-start={visibleWindow.start} data-virtual-end={visibleWindow.end}
        onScroll={(event) => {
          const el = event.currentTarget;
          setScrollTop(el.scrollTop);
          setHeight(el.clientHeight);
        }}
        onKeyDown={moveFocus}>
        <div style={{ height: visibleWindow.topPx ?? 0 }} aria-hidden="true" />
        <ol className="ops-rows">
          {visibleWindow.rows.map((row) => {
            if (row.kind !== "step") {
              const isCollapsed = collapsed.has(row.key);
              const label = row.kind === "session" && row.label === "Unassigned"
                ? `Unassigned · machine scope · ${unassignedCount} event${unassignedCount === 1 ? "" : "s"}`
                : row.label;
              return (
                <li className="ops-group" data-group={row.kind} data-level={row.level} data-row-key={row.key} key={row.key}>
                  <button type="button" className="ops-group-toggle" aria-expanded={!isCollapsed}
                    title={row.detail}
                    onClick={() => toggleGroup(row.key)}>
                    <span aria-hidden="true">{isCollapsed ? "▸" : "▾"}</span> {label}
                  </button>
                </li>
              );
            }
            const id = row.event!.request_id ?? row.event!.id;
            return (
              <li className="ops-row-step" data-row-key={row.key} key={row.key}>
                <TypedCard event={row.event!} expanded={expandedIds.has(row.event!.id)}
                  onToggle={onToggleCard} onOpenFrame={onOpenFrame} onDecision={onDecision}
                  decisionPending={Boolean(decisionPending?.has(id))}
                  onTakeover={onTakeover} takeoverWired={takeoverWired}
                  m1Mounted={m1Mounted} availableFrameIds={availableFrameIds}
                  activeFrameId={activeFrameId} />
              </li>
            );
          })}
        </ol>
        <div style={{ height: visibleWindow.bottomPx ?? 0 }} aria-hidden="true" />
        <p className="ops-tail" data-next={next ?? ""} data-cap={counts?.cap ?? ""}
          data-cap-reached={capReached ? "true" : "false"}>
          {counts?.steps != null ? `Showing newest ${counts.steps} steps` : "Showing the newest steps"}
          {capReached && counts?.cap != null ? ` · the ${counts.cap}-step cap dropped older steps` : ""}
          {more ? ` · more available from ${next ?? "an unknown cursor"}` : ""}
        </p>
      </div>
    </section>
  );
}
