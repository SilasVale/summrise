/**
 * One Ops workspace, three zones: status (single source of truth), rail, timeline + artifacts.
 * The same component tree serves panel and console; only props differ. M0 injects events instead of
 * calling `/ops/*`, so a backend that does not exist yet cannot break the page — and, crucially,
 * an unwired stream is named as unwired rather than reported as an empty machine.
 */
import { useCallback, useEffect, useMemo, useState } from "react";
import { ArtifactPane } from "./ArtifactPane";
import { ArtifactSheet } from "./ArtifactSheet";
import { BrowserViewport } from "./BrowserViewport";
import { EmptyStateKit, OpsBanner } from "./EmptyStateKit";
import { FrameAnchorTarget } from "./FrameAnchor";
import { FrameTargetPicker } from "./FrameTargetPicker";
import { opsStreamEnabled } from "./opsFlag";
import { groupOpsEvents, selectOpsEmptyKey } from "./opsMerge";
import { OpsRail } from "./OpsRail";
import { opsClock } from "./opsTime";
import { deriveOpsHealth, OpsStatusBar, type OpsMode } from "./OpsStatusBar";
import type { OpsTakeoverResponse } from "./opsApi";
import { Timeline } from "./Timeline";
import { TakeoverConfirm } from "./TakeoverConfirm";
import { useFrameStream } from "./useFrameStream";
import type {
  OpsArtifact, OpsBannerKey, OpsDecision, OpsEventView, OpsGap, OpsGroupCounts,
  OpsReceipt, OpsSourceStates, OpsTakeoverRequest, OpsUiCard
} from "./opsTypes";

const FILTERS: readonly (OpsUiCard | "all")[] = [
  "all", "agent_step", "terminal", "browser", "screenshot", "file_diff",
  "screen_op", "file_op", "release_ci", "approval", "decision"
];

/**
 * O3: the buttons used to print the raw wire key (`agent_step`, `file_diff`, …). One human name per
 * key, in the operator's words; `data-filter-value` keeps the raw key for the contract.
 */
const FILTER_LABELS: Readonly<Record<OpsUiCard | "all", string>> = {
  all: "All",
  agent_step: "Steps",
  terminal: "Terminal",
  browser: "Browser",
  screenshot: "Screenshots",
  file_diff: "File changes",
  screen_op: "Screen actions",
  file_op: "File actions",
  release_ci: "Release/CI",
  approval: "Approvals",
  decision: "Decisions"
};

function artifactFor(event: OpsEventView | undefined): OpsArtifact | undefined {
  if (!event) return undefined;
  if (event.frame) {
    return {
      id: event.frame.id,
      kind: event.frame.kind === "capture" ? "frame" : event.frame.kind,
      // O11: the title leads with the human card name, not the raw wire key.
      title: `${FILTER_LABELS[event.ui_card]} · ${event.args_summary}`,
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
  /** Real device id used as the takeover target; absent falls back to the display name. */
  deviceId?: string;
  session?: string;
  /** The one CDP target the console's configured upstream dials; never a viewer-chosen value. */
  frameTarget?: string;
  run?: string;
  version?: string;
  mode?: OpsMode;
  events?: readonly OpsEventView[];
  counts?: OpsGroupCounts;
  readable?: boolean;
  reportedOnly?: boolean;
  capReached?: boolean;
  managedChrome?: boolean;
  /** Real retained frame ids from the backend; absent means availability is unknown, not "evicted". */
  retainedFrameIds?: readonly string[] | ReadonlySet<string>;
  banners?: readonly OpsBannerKey[];
  receipts?: Readonly<Record<string, OpsReceipt>>;
  /** `/ops/query` slots (master §6). Absent means the source has not been wired yet. */
  wired?: boolean;
  /** A wired caller is still reading its first answer: show a loading state, not "unwired". */
  connecting?: boolean;
  next?: string | null;
  more?: boolean;
  gaps?: readonly OpsGap[];
  sourceStates?: OpsSourceStates;
  lastSeenMs?: number;
  onDecision?: (requestId: string, value: OpsDecision) => void;
  /** M1 takeover seam; inert unless both the callback and `wired` are present. */
  onTakeover?: (request: OpsTakeoverRequest) => void;
  /** L2 takeover door. The confirm step and the real receipt belong to this seam only. */
  takeoverApi?: (request: OpsTakeoverRequest) => Promise<OpsTakeoverResponse>;
  onAction?: (key: string) => void;
  /** Re-read the ops source. The only empty-state action the workspace can perform itself. */
  onRetry?: () => void;
}

export function OpsWorkspace({
  machine, deviceId, session, frameTarget, run, version, mode: initialMode = "live",
  events = [], counts, readable = true, reportedOnly = false,
  capReached = false, managedChrome = true, retainedFrameIds, banners = [], receipts,
  wired = false, connecting = false, next, more = false, gaps = [], sourceStates, lastSeenMs,
  onDecision, onTakeover, takeoverApi, onAction, onRetry
}: OpsWorkspaceProps) {
  const [filter, setFilter] = useState<OpsUiCard | "all">("all");
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [mode, setMode] = useState<OpsMode>(initialMode);
  const [liveMessage, setLiveMessage] = useState("");
  const [sentDecisions, setSentDecisions] = useState<ReadonlySet<string>>(new Set());
  // Only a caller that owns the backend can supply real receipts. Never synthesise one here.
  const allReceipts: Readonly<Record<string, OpsReceipt>> = receipts ?? {};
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

  // M1 mount gate. Only an explicit on (or a host/test override) mounts the new components; the
  // legacy off tree above is untouched. A real target exists only when a wired caller owns it.
  const streamMounted = opsStreamEnabled();
  // A session names a log stream, the frame target names the page the device is casting. They are
  // different nouns: a session id must never become the frame target. Only a wired caller gets a
  // stream at all.
  const streamTarget = wired ? frameTarget : undefined;
  const stream = useFrameStream(streamTarget, streamMounted && wired && Boolean(streamTarget));
  const viewportNode = streamMounted ? (
    <BrowserViewport
      state={stream.state}
      frame={stream.frame}
      stats={stream.stats}
      lastFrameAtMs={stream.lastFrameAtMs}
      stateReason={stream.error?.code}
      onRefreshFrame={stream.state === "stalled"
        ? () => setLiveMessage("Frame refresh requested · no confirmation yet") : undefined}
      onHowToInstall={(key) => { setLiveMessage(`${key} · install guidance requested`); onAction?.(key); }} />
  ) : undefined;
  const pickerNode = streamMounted && wired && streamTarget ? (
    <FrameTargetPicker
      targets={stream.targets}
      current={stream.currentTarget ?? streamTarget}
      deviceId={deviceId}
      error={stream.error}
      onSelect={(next) => {
        // In band, on the same socket: the server owns the takeover gate and the switch limit.
        // Reopening with a new target would bypass both.
        stream.switchTarget(next);
        setLiveMessage(`Frame target: ${next}`);
      }}
      onRefresh={stream.requestTargets} />
  ) : undefined;
  const anchorNode = streamMounted && artifact?.frame ? (
    <FrameAnchorTarget
      frame={artifact.frame}
      step={selected?.step}
      availableFrameIds={retainedFrameIds}
      onJumpStep={selected ? (step) => {
        setSelectedId(selected.id);
        setLiveMessage(`Jumped to step ${step}`);
      } : undefined} />
  ) : undefined;

  const decide = useCallback((requestId: string, value: OpsDecision) => {
    setSentDecisions((current) => new Set([...current, requestId]));
    setLiveMessage(
      `${value === "allow" ? "Allowed" : value === "deny" ? "Denied" : "Cancelled"} · receipt pending${wired ? "" : " (not wired)"}`
    );
    onDecision?.(requestId, value);
  }, [onDecision, wired]);

  const takeover = useCallback((request: OpsTakeoverRequest) => onTakeover?.(request), [onTakeover]);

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

  // O7: this banner is about the DEVICE source, not the relay. In local mode there is no relay at
  // all, so L2 reports relay:"down" by definition and a permanent "relay lost" banner would be
  // false (deriveOpsHealth ignores relay for the same reason). The closed banner key stays
  // `relay-lost`; the sentence names what actually stopped and when the last view arrived.
  const deviceLost = sourceStates?.device === "down";
  const deviceLostMessage = deviceLost
    ? `The machine stopped sending. Last known view from ${lastSeenMs != null ? opsClock(lastSeenMs) : "an unknown time"} (not live).`
    : undefined;
  // The strip is the one place health is stated, so it gets the real derivation, not a default.
  const health = useMemo(() => deriveOpsHealth({ wired, sourceStates }), [wired, sourceStates]);

  return (
    <div className="ops-workspace" data-ops-stream="on" data-filter={filter} data-wired={wired ? "true" : "false"}>
      <OpsStatusBar machine={machine} session={session} run={run} mode={mode}
        health={health}
        onMode={(next) => { setMode(next); setLiveMessage(`Mode: ${next}`); }}
        attention={actionItems} liveMessage={liveMessage} />

      <div className="ops-body">
        <OpsRail version={version} machine={machine} detailsOpen={detailsOpen}
          active={filter === "agent_step" ? "steps" : "ops"}
          onOps={() => setFilter("all")}
          onToggleDetails={() => setDetailsOpen((open) => !open)}
          onSteps={() => setFilter("agent_step")}
          onFleet={() => setLiveMessage("Fleet view is not available yet")} />

        <main className="ops-main" id="main" tabIndex={-1}>
          {deviceLost && <OpsBanner bannerKey="relay-lost" message={deviceLostMessage}
            onAction={() => onAction?.("reconnect")} />}
          {banners.filter((key) => key !== "relay-lost").map((banner) => (
            <OpsBanner key={banner} bannerKey={banner} onAction={() => onAction?.(banner)} />
          ))}
          {gaps.length > 0 && (
            <p className="ops-gaps" data-gaps={gaps.length} role="status">
              {gaps.length} gap{gaps.length === 1 ? "" : "s"} in the record; older steps were not retained.
              {gaps[0]?.reason ? ` ${gaps[0].reason}` : ""}
            </p>
          )}

          {streamMounted && wired && takeoverApi && deviceId && (
            <TakeoverConfirm target={deviceId} api={takeoverApi} />
          )}

          {!wired ? (
            connecting ? (
              <div className="ops-unwired" data-ops-loading="true" role="status">
                <p>Connecting to the ops stream…</p>
              </div>
            ) : (
              <div className="ops-unwired" data-ops-unwired="true" role="status">
                <p>The ops stream is not connected. No event data is shown.</p>
                <p className="ops-unwired-note">This is not a claim that the machine has no session.</p>
                {onRetry && <button type="button" className="ops-unwired-retry" onClick={onRetry}>Retry</button>}
              </div>
            )
          ) : (
            <>
              <div className="ops-toolbar" role="group" aria-label="Card type filters">
                {FILTERS.map((entry) => (
                  <button key={entry} type="button" className="ops-filter" aria-pressed={filter === entry}
                    data-filter-value={entry} onClick={() => setFilter(entry)}>
                    {FILTER_LABELS[entry]}
                  </button>
                ))}
                {/* O16: clearing is a toolbar action, not a rail destination. */}
                <button type="button" className="ops-filter ops-filter-clear"
                  disabled={filter === "all"} onClick={() => setFilter("all")}>Clear filters</button>
              </div>

              {emptyKey ? (
                <EmptyStateKit emptyKey={emptyKey} machine={machine} cap={counts?.cap}
                  actionDisabled={emptyKey !== "E5" && !(emptyKey === "E3" ? onRetry : onAction)}
                  onAction={(key) => {
                    if (key === "E5") { setFilter("all"); return; }
                    if (key === "E3" && onRetry) { onRetry(); return; }
                    onAction?.(key);
                  }} />
              ) : (
                <Timeline rows={rows} counts={counts} next={next} more={more} capReached={capReached}
                  expandedIds={expanded} onToggleCard={toggleCard} onOpenFrame={openFrame}
                  onDecision={decide} decisionPending={sentDecisions}
                  onTakeover={takeover} takeoverWired={Boolean(wired && onTakeover)}
                  m1Mounted={streamMounted} availableFrameIds={retainedFrameIds}
                  activeFrameId={selected?.frame?.id}
                  pausedMessage={mode === "paused" ? "Paused · new steps waiting" : undefined}
                  onJumpToNow={() => { setMode("live"); setLiveMessage("Jumped to now"); }} />
              )}
            </>
          )}
        </main>

        <ArtifactPane artifact={artifact} viewport={viewportNode} anchor={anchorNode}
          picker={pickerNode} />
      </div>

      <nav className="ops-appbar" aria-label="Ops quick navigation">
        <button type="button" aria-pressed={filter === "all"} onClick={() => setFilter("all")}>Activity</button>
        <button type="button" aria-pressed={filter === "agent_step"} onClick={() => setFilter("agent_step")}>Steps</button>
        <button type="button" data-appbar="terminal" onClick={() => onAction?.("terminal")}>Terminal</button>
        <button type="button" data-appbar="machine-details" aria-expanded={detailsOpen}
          aria-controls="ops-machine-details" onClick={() => setDetailsOpen((open) => !open)}>Machine details</button>
      </nav>

      <div id="ops-artifact-sheet">
        <ArtifactSheet artifact={artifact} open={sheetOpen} onClose={() => setSheetOpen(false)}
          viewport={viewportNode} anchor={anchorNode} picker={pickerNode} />
      </div>
    </div>
  );
}
