/**
 * One Ops workspace, three zones: status (single source of truth), rail, timeline + artifacts.
 * The same component tree serves panel and console; only props differ. M0 injects events instead of
 * calling `/ops/*`, so a backend that does not exist yet cannot break the page.
 */
import { useCallback, useEffect, useMemo, useState } from "react";
import { ArtifactPane } from "./ArtifactPane";
import { ArtifactSheet } from "./ArtifactSheet";
import { EmptyStateKit, OpsBanner } from "./EmptyStateKit";
import { groupOpsEvents, selectOpsEmptyKey } from "./opsMerge";
import { OpsRail } from "./OpsRail";
import { OpsStatusBar, type OpsMode } from "./OpsStatusBar";
import { Timeline } from "./Timeline";
import type {
  OpsArtifact, OpsBannerKey, OpsDecision, OpsEventView, OpsGroupCounts, OpsReceipt, OpsUiCard
} from "./opsTypes";

const FILTERS: readonly (OpsUiCard | "all")[] = [
  "all", "agent_step", "terminal", "browser", "screenshot", "file_diff",
  "screen_op", "file_op", "release_ci", "approval", "decision"
];

function artifactFor(event: OpsEventView | undefined): OpsArtifact | undefined {
  if (!event) return undefined;
  if (event.frame) {
    return {
      id: event.frame.id,
      kind: event.frame.kind === "capture" ? "frame" : event.frame.kind,
      title: `${event.ui_card} · ${event.args_summary}`,
      frame: event.frame,
      href: event.links?.shot ?? event.links?.evidence
    };
  }
  const href = event.links?.diff ?? event.links?.evidence ?? event.links?.run ?? event.links?.journal;
  if (event.ui_card === "file_diff" || href) {
    return {
      id: `a:${event.id}`,
      kind: event.ui_card === "file_diff" ? "diff" : "log",
      title: event.path ?? event.args_summary,
      href,
      inserted: event.added,
      deleted: event.removed,
      summary: event.result_summary
    };
  }
  return undefined;
}

export interface OpsWorkspaceProps {
  machine: string;
  session?: string;
  run?: string;
  version?: string;
  mode?: OpsMode;
  events?: readonly OpsEventView[];
  counts?: OpsGroupCounts;
  readable?: boolean;
  reportedOnly?: boolean;
  capReached?: boolean;
  managedChrome?: boolean;
  banners?: readonly OpsBannerKey[];
  receipts?: Readonly<Record<string, OpsReceipt>>;
  onDecision?: (requestId: string, value: OpsDecision) => void;
  onAction?: (key: string) => void;
}

export function OpsWorkspace({
  machine, session, run, version, mode: initialMode = "live",
  events = [], counts, readable = true, reportedOnly = false,
  capReached = false, managedChrome = true, banners = [], receipts,
  onDecision, onAction
}: OpsWorkspaceProps) {
  const [filter, setFilter] = useState<OpsUiCard | "all">("all");
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [mode, setMode] = useState<OpsMode>(initialMode);
  const [liveMessage, setLiveMessage] = useState("");
  const [ownReceipts, setOwnReceipts] = useState<Record<string, OpsReceipt>>({});

  const allReceipts: Readonly<Record<string, OpsReceipt>> = { ...ownReceipts, ...(receipts ?? {}) };
  const visibleEvents = useMemo(
    () => (filter === "all" ? events : events.filter((event) => event.ui_card === filter))
      .map((event) => {
        const receipt = allReceipts[event.request_id ?? event.id];
        return receipt ? { ...event, receipt } : event;
      }),
    [events, filter, allReceipts]
  );
  const rows = useMemo(() => groupOpsEvents(visibleEvents), [visibleEvents]);

  const actionItems = events.filter(
    (event) => event.ui_card === "approval" && !allReceipts[event.request_id ?? event.id]
  ).length;

  const emptyKey = useMemo(() => selectOpsEmptyKey({
    readable,
    sessions: counts?.sessions ?? new Set(events.map((event) => event.session || "Unassigned")).size,
    calls: counts?.calls ?? events.length,
    reportedOnly,
    capReached,
    filterActive: filter !== "all",
    managedChrome
  }), [readable, counts, events, reportedOnly, capReached, filter, managedChrome]);

  const selected = events.find((event) => event.id === selectedId);
  const artifact = artifactFor(selected);

  const decide = useCallback((requestId: string, value: OpsDecision) => {
    const receipt: OpsReceipt = {
      value, by: "you", at_ms: Date.now(), audit: `#${requestId}`
    };
    setOwnReceipts((current) => ({ ...current, [requestId]: receipt }));
    setLiveMessage(`${value === "allow" ? "Allowed" : value === "deny" ? "Denied" : "Cancelled"} by you · audit ${receipt.audit}`);
    onDecision?.(requestId, value);
  }, [onDecision]);

  useEffect(() => {
    const onKey = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") setSheetOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const toggleCard = useCallback((id: string) => setExpanded((current) => {
    const next = new Set(current);
    if (next.has(id)) next.delete(id); else next.add(id);
    return next;
  }), []);

  const openFrame = useCallback((event: OpsEventView) => {
    setSelectedId(event.id);
    setSheetOpen(true);
  }, []);

  return (
    <div className="ops-workspace" data-ops-stream="on" data-filter={filter}>
      <OpsStatusBar machine={machine} session={session} run={run} mode={mode}
        onMode={(next) => { setMode(next); setLiveMessage(`Mode: ${next}`); }}
        attention={actionItems} liveMessage={liveMessage} />

      <div className="ops-body">
        <OpsRail version={version} machine={machine}
          onActivity={() => setFilter("agent_step")}
          onFleet={() => setLiveMessage("Fleet view is not available in M0")}
          onClearFilters={() => setFilter("all")} />

        <main className="ops-main" id="main" tabIndex={-1}>
          {banners.map((banner) => (
            <OpsBanner key={banner} bannerKey={banner}
              onAction={() => onAction?.(banner)} />
          ))}

          <div className="ops-toolbar" role="group" aria-label="Card type filters">
            {FILTERS.map((entry) => (
              <button key={entry} type="button" className="ops-filter" aria-pressed={filter === entry}
                data-filter-value={entry} onClick={() => setFilter(entry)}>
                {entry === "all" ? "All" : entry}
              </button>
            ))}
          </div>

          {emptyKey ? (
            <EmptyStateKit emptyKey={emptyKey} machine={machine}
              onAction={(key) => { setFilter("all"); onAction?.(key); }} />
          ) : (
            <Timeline rows={rows} counts={counts}
              expandedIds={expanded} onToggleCard={toggleCard} onOpenFrame={openFrame}
              onDecision={decide} activeFrameId={selected?.frame?.id}
              pausedMessage={mode === "paused" ? "Paused · new steps waiting" : undefined}
              onJumpToNow={() => { setMode("live"); setLiveMessage("Jumped to now"); }} />
          )}

        </main>

        <ArtifactPane artifact={artifact} />
      </div>

      <nav className="ops-appbar" aria-label="Ops quick navigation">
        <button type="button" aria-pressed={filter === "all"} onClick={() => setFilter("all")}>Ops</button>
        <button type="button" aria-pressed={filter === "agent_step"} onClick={() => setFilter("agent_step")}>Activity</button>
        <button type="button" onClick={() => setSheetOpen((open) => !open)} aria-expanded={sheetOpen}
          aria-controls="ops-artifact-sheet">Artifacts</button>
      </nav>

      <div id="ops-artifact-sheet">
        <ArtifactSheet artifact={artifact} open={sheetOpen} onClose={() => setSheetOpen(false)} />
      </div>
    </div>
  );
}
