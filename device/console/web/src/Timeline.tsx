/**
 * Virtualized session → txn → call → step timeline. Group rows and counts are server-supplied;
 * the DOM only windows them. One playhead sentence; no per-card aria-live and no `aria-current`.
 */
import { useRef, useState, type KeyboardEvent } from "react";
import { TypedCard } from "./TypedCard";
import { virtualizeOpsRows, type OpsRow } from "./opsMerge";
import type { OpsDecision, OpsEventView, OpsGroupCounts } from "./opsTypes";

const ROW_HEIGHT = 28;

export function Timeline({
  rows,
  counts,
  expandedIds,
  onToggleCard,
  onOpenFrame,
  onDecision,
  activeFrameId,
  pausedMessage,
  onJumpToNow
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
}) {
  const scroller = useRef<HTMLDivElement>(null);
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

  const measuredHeight = scroller.current?.clientHeight || height || 800;
  const visibleWindow = virtualizeOpsRows(visibleRows, scrollTop, measuredHeight, ROW_HEIGHT);
  const spacerTop = visibleWindow.start * ROW_HEIGHT;
  const spacerBottom = Math.max(0, (visibleWindow.total - visibleWindow.end) * ROW_HEIGHT);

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
      <div className="ops-timeline-scroll" ref={scroller} tabIndex={0}
        aria-label="Timeline rows; use arrow keys to move"
        onScroll={(event) => {
          const el = event.currentTarget;
          setScrollTop(el.scrollTop);
          setHeight(el.clientHeight);
        }}
        onKeyDown={moveFocus}>
        <div style={{ height: spacerTop }} aria-hidden="true" />
        <ol className="ops-rows">
          {visibleWindow.rows.map((row) => {
            if (row.kind !== "step") {
              const isCollapsed = collapsed.has(row.key);
              const label = row.kind === "session" && row.label === "Unassigned" && counts?.cap
                ? `Unassigned · machine scope (${counts.cap})`
                : row.label;
              return (
                <li className="ops-group" data-group={row.kind} data-level={row.level} key={row.key}>
                  <button type="button" className="ops-group-toggle" aria-expanded={!isCollapsed}
                    onClick={() => toggleGroup(row.key)}>
                    <span aria-hidden="true">{isCollapsed ? "▸" : "▾"}</span> {label}
                  </button>
                </li>
              );
            }
            return (
              <li className="ops-row-step" key={row.key}>
                <TypedCard event={row.event!} expanded={expandedIds.has(row.event!.id)}
                  onToggle={onToggleCard} onOpenFrame={onOpenFrame} onDecision={onDecision}
                  activeFrameId={activeFrameId} />
              </li>
            );
          })}
        </ol>
        <div style={{ height: spacerBottom }} aria-hidden="true" />
        <p className="ops-tail">Showing newest {counts?.cap ?? 200} steps · older not retained</p>
      </div>
    </section>
  );
}
