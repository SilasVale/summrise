/**
 * Option D workbench (design/d-monochrome board-1 default; board-2 Mission Control).
 *
 * The app frame is ported 1:1 from `summrise-d.html` / `d.css`: 52px topbar, 56px icon rail,
 * 320px AI-ops sidebar, stagewrap with the silver-glass stage and overlapping Browser
 * (observation frame) + dark Terminal (observation text) windows, centered Dock and caption.
 * Everything is driven by the real task/event state passed from `LocalApp`; the only fixture is
 * the backend that feeds it. Observation windows are read-only (no inputs, no controls, no
 * editable surface): frames are validated `<img>`/text from `useTaskObserve`, with honest
 * placeholders. After takeover (`handed_over`) the same windows host the interactive operator
 * views (`你已接手`). No-task state is the same workbench with an empty ops sidebar
 * (`当前没有 AI 任务`) and this machine's normal sessions in the stage.
 */
import { useEffect, useRef, useState, type ReactNode } from "react";
import logoUrl from "../logo.svg";
import { AI_COPY as C } from "./localAiCopy";
import {
  aiApprovalView,
  aiCallTitle,
  aiElapsedClock,
  aiElapsedMs,
  type AiApproval,
  type AiApprovalState,
  type AiCallView,
  type AiInflightCall,
  type AiLiveStatus,
  type AiStepView,
  type AiTask,
  type AiTaskView,
  type AiTaskState,
  type AiWindowKind
} from "./localAiModel";
import {
  dApprovalNote,
  dBrowserAddress,
  dBrowserTitle,
  dCallMeta,
  dClockMinutes,
  dClockSeconds,
  dFilteredCards,
  dFilteredSteps,
  dFrameSlot,
  dLiveChip,
  dNextStepNote,
  dOpsCounts,
  dPlanDisplay,
  dStepDuration,
  dTerminalCommand,
  dTerminalSegments,
  dTerminalTitleCommand,
  type DOpsFilter
} from "./dModel";
import {
  observePrimaryBrowser,
  observePrimaryTerminal,
  observeSessions,
  type ObserveState
} from "./observeState";

export type DMachineOption = { key: string; name: string; online: boolean; remote: boolean };

export type DDecisionError = {
  approvalId: string;
  decision: "allow_once" | "deny";
  text: string;
  retry: boolean;
};

export type DTakeoverState = {
  busy: boolean;
  error: string | null;
  inflight: AiInflightCall[];
};

export type DWorkbenchProps = {
  // shell + navigation
  machineName: string;
  machineOptions: DMachineOption[];
  machineKey: string;
  onSelectMachine: (key: string) => void;
  groupState: "checking" | "local" | "joined" | "unreachable";
  groupChipLabel: string | null;
  groupChipWarn: boolean;
  hasGroup: boolean;
  onOpenGroup: () => void;
  onOpenGroupPanel: () => void;
  onOpenMCP: () => void;
  onOpenTools: () => void;
  onOpenSystem: () => void;
  onOpenFleet: (page: "overview" | "machines" | "activity" | "access") => void;
  onRefresh: () => void;
  onReloadTasks: () => void;

  // task + AI ops state
  task: AiTask | null;
  view: AiTaskView | null;
  pendingApprovals: AiApproval[];
  history: AiApproval[];
  recentTasks: AiTask[];
  onSelectTask: (id: string) => void;
  nowMs: number;
  liveStatus: AiLiveStatus;
  operatorPaused: boolean;
  feedLive: boolean;
  tasksState: "connecting" | "ok" | "failed";
  remote: boolean;

  // observation
  observation: ObserveState;
  observeLiveSinceMs: number | null;
  onObserveRetry: () => void;

  // approval decisions
  decidingApprovalId: string | null;
  decisionError: DDecisionError | null;
  onDecide: (approval: AiApproval, decision: "allow_once" | "deny") => void;
  onRetryDecision: (approval: AiApproval, decision: "allow_once" | "deny") => void;

  // pause / takeover / handback / end / cancel
  pauseBusy: boolean;
  pauseError: string | null;
  pausedForTask: boolean;
  onTogglePause: () => void;
  takeover: DTakeoverState;
  onTakeover: () => void;
  onCancelInflightTakeover: () => void;
  onWaitRetryTakeover: () => void;
  handbackBusy: boolean;
  handbackError: string | null;
  onHandback: () => void;
  endDialogOpen: boolean;
  onOpenEnd: () => void;
  onCloseEnd: () => void;
  onConfirmEnd: (outcome: "completed" | "aborted", reason: string) => void;
  endBusy: boolean;
  endError: string | null;
  onCancelCall: (trace: string) => void;
  cancellingTrace: string | null;
  cancelError: { trace: string; text: string } | null;

  // stage
  focusedWindow: AiWindowKind;
  windowTabs: AiWindowKind[];
  follow: boolean;
  onFocusWindow: (window: AiWindowKind) => void;
  onToggleFollow: () => void;
  missionOpen: boolean;
  onOpenMission: () => void;
  onCloseMission: () => void;
  interactiveTerminal: ReactNode | null;
  interactiveBrowser: ReactNode | null;
  embeddedFiles: ReactNode | null;
  embeddedRuns: ReactNode | null;
  embeddedScreen: ReactNode | null;

  // ops collapse
  opsOpen: boolean;
  onToggleOps: () => void;
  onRailHome: () => void;
};

type StepClass = "done" | "active" | "approve" | "pending" | "failed";

function stepClassOf(state: AiStepView["state"]): StepClass {
  switch (state) {
    case "waiting":
      return "approve";
    case "active":
      return "active";
    case "done":
      return "done";
    case "failed":
      return "failed";
    default:
      return "pending";
  }
}

function callClassOf(call: AiCallView): StepClass {
  switch (call.state) {
    case "running":
      return "active";
    case "waiting":
      return "approve";
    case "done":
      return "done";
    case "failed":
    case "denied":
    case "refused":
    case "cancelled":
    case "expired":
      return "failed";
    default:
      return "pending";
  }
}

function formatCallTime(call: AiCallView): string {
  if (call.state === "running") return "进行中";
  if (call.state === "waiting") return "等待确认";
  if (call.state === "pending") return "待执行";
  if (call.durationMs !== null && call.durationMs >= 0) {
    return call.durationMs >= 10_000 ? `${Math.round(call.durationMs / 1000)}s` : `${(Math.round(call.durationMs / 100) / 10).toFixed(1)}s`;
  }
  return C.callState[call.state];
}

function approvalStateWord(state: AiApprovalState): string {
  switch (state) {
    case "allowed_once":
      return C.allowedOnceShort;
    case "denied":
      return C.deniedShort;
    case "expired":
      return C.expiredShort;
    case "cancelled":
      return C.cancelledShort;
    case "unavailable":
      return C.unavailableShort;
    default:
      return C.pendingTag;
  }
}

/* ── icons (mockup geometry) ─────────────────────────────────────────────────────────────── */

function Lights() {
  return (
    <div className="lights" aria-hidden="true">
      <i className="r" />
      <i className="y" />
      <i className="g" />
    </div>
  );
}

function IconSparkle() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
      <path d="M12 3l1.9 5.6L19.5 10l-5.6 1.9L12 17.5l-1.9-5.6L4.5 10l5.6-1.4L12 3z" strokeLinejoin="round" />
    </svg>
  );
}
function IconChat() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
      <path d="M21 12a8.5 8.5 0 0 1-12.6 7.4L4 20l1-4.2A8.5 8.5 0 1 1 21 12z" strokeLinejoin="round" />
    </svg>
  );
}
function IconTerminal() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
      <rect x="3" y="4" width="18" height="13" rx="2.2" />
      <path d="M8 21h8M12 17v4" strokeLinecap="round" />
      <path d="M9.5 9.5l2 2-2 2M13.5 13.5h2.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}
function IconGrid() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
      <rect x="3.5" y="3.5" width="7" height="7" rx="1.8" />
      <rect x="13.5" y="3.5" width="7" height="7" rx="1.8" />
      <rect x="3.5" y="13.5" width="7" height="7" rx="1.8" />
      <rect x="13.5" y="13.5" width="7" height="7" rx="1.8" />
    </svg>
  );
}
function IconGear() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
      <circle cx="12" cy="12" r="3" />
      <path d="M19.4 15a1.7 1.7 0 0 0 .34 1.87l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.7 1.7 0 0 0-1.87-.34 1.7 1.7 0 0 0-1.03 1.56V21a2 2 0 1 1-4 0v-.09A1.7 1.7 0 0 0 8.9 19.3a1.7 1.7 0 0 0-1.87.34l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.7 1.7 0 0 0 4.7 15a1.7 1.7 0 0 0-1.56-1.03H3a2 2 0 1 1 0-4h.09A1.7 1.7 0 0 0 4.7 8.9a1.7 1.7 0 0 0-.34-1.87l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.7 1.7 0 0 0 9 4.7a1.7 1.7 0 0 0 1.03-1.56V3a2 2 0 1 1 4 0v.09A1.7 1.7 0 0 0 15.1 4.7a1.7 1.7 0 0 0 1.87-.34l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.7 1.7 0 0 0 19.3 9c.13.62.68 1.03 1.56 1.03H21a2 2 0 1 1 0 4h-.09a1.7 1.7 0 0 0-1.51 1z" strokeLinecap="round" />
    </svg>
  );
}
function IconMore() {
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      <circle cx="5" cy="12" r="1.5" />
      <circle cx="12" cy="12" r="1.5" />
      <circle cx="19" cy="12" r="1.5" />
    </svg>
  );
}
function IconBrowser() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
      <circle cx="12" cy="12" r="9" />
      <path d="M3 12h18M12 3c2.6 2.6 4 5.6 4 9s-1.4 6.4-4 9c-2.6-2.6-4-5.6-4-9s1.4-6.4 4-9z" />
    </svg>
  );
}
function IconFolder() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
      <path d="M3.5 7.5A2.5 2.5 0 0 1 6 5h3.6l2 2.4H18a2.5 2.5 0 0 1 2.5 2.5v6.6A2.5 2.5 0 0 1 18 19H6a2.5 2.5 0 0 1-2.5-2.5V7.5z" strokeLinejoin="round" />
    </svg>
  );
}
function IconMission() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" aria-hidden="true">
      <rect x="3.5" y="4.5" width="7.2" height="6.2" rx="1.6" />
      <rect x="13.3" y="4.5" width="7.2" height="6.2" rx="1.6" />
      <rect x="3.5" y="13.3" width="7.2" height="6.2" rx="1.6" />
      <rect x="13.3" y="13.3" width="7.2" height="6.2" rx="1.6" />
    </svg>
  );
}
function IconPause() {
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" width="11" height="11" aria-hidden="true">
      <rect x="6" y="5" width="4" height="14" rx="1" />
      <rect x="14" y="5" width="4" height="14" rx="1" />
    </svg>
  );
}
function IconPlay() {
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" width="11" height="11" aria-hidden="true">
      <path d="M8 5.5v13l11-6.5z" />
    </svg>
  );
}
function IconHand() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" width="12" height="12" aria-hidden="true">
      <path d="M8 13V5.5a1.5 1.5 0 0 1 3 0V11m0-5.5a1.5 1.5 0 0 1 3 0V11m0-4.5a1.5 1.5 0 0 1 3 0V11m0-2.5a1.5 1.5 0 0 1 3 0V15a6 6 0 0 1-6 6h-1.5a6 6 0 0 1-5-2.7L6 14.5a1.6 1.6 0 0 1 2.4-2L8 13" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}
function IconCheck() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3" aria-hidden="true">
      <path d="M5 12.5l4.2 4.2L19 7" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}
function IconLock() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" width="11" height="11" aria-hidden="true">
      <rect x="5" y="10.5" width="14" height="9.5" rx="2" />
      <path d="M8 10.5V8a4 4 0 0 1 8 0v2.5" />
    </svg>
  );
}

/* ── Topbar ──────────────────────────────────────────────────────────────────────────────── */

function DTopbar(props: DWorkbenchProps) {
  const { task, liveStatus, operatorPaused, pausedForTask, nowMs } = props;
  const [accountOpen, setAccountOpen] = useState(false);
  const [taskMenuOpen, setTaskMenuOpen] = useState(false);
  const taskChoices: AiTask[] = [];
  if (task !== null) taskChoices.push(task);
  for (const entry of props.recentTasks) {
    if (!taskChoices.some((known) => known.id === entry.id)) taskChoices.push(entry);
  }
  useEffect(() => {
    setTaskMenuOpen(false);
  }, [task?.id]);
  const live = dLiveChip({
    task,
    liveStatus,
    operatorPaused,
    elapsedMs: task !== null ? aiElapsedMs(task.startedAtMs, nowMs) : 0
  });
  const liveClass = live.tone === "operating" ? "" : live.tone === "paused" ? "warn" : live.tone === "handed" || live.tone === "detached" ? "ink" : "muted";
  const groupChip = props.groupChipLabel;
  const showPause = task !== null && task.state === "running" && !props.remote;
  const canPause = showPause && !props.remote && !(task?.aiDetached === true);
  return (
    <>
      <header className="topbar" data-lf-topbar="true" data-lf-group-state={props.groupState}>
        <div className="tl">
          <button
            type="button"
            className="d-brand"
            data-lf-brand="true"
            aria-label="Summrise"
            title="Summrise"
            onClick={() => {
              if (props.hasGroup) props.onOpenFleet("overview");
              else props.onRailHome();
            }}
          >
            <span className="tmark smarktile">
              <img className="smark" src={logoUrl} alt="" width={26} height={26} />
            </span>
            <span className="ds">Summrise</span>
          </button>
          <span className="vsep" aria-hidden="true" />
          <nav className="crumb" data-lf-breadcrumb="true" aria-label="当前位置">
            <svg className="csvg" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
              <path d="M4 6h16M4 12h10M4 18h13" strokeLinecap="round" />
            </svg>
            <span>本机</span>
            <span className="slash" aria-hidden="true">/</span>
            {(() => {
              const current = props.machineOptions.find((option) => option.key === props.machineKey);
              const label = current === undefined ? (props.machineOptions[0]?.name ?? "本机") : `${current.name}${current.remote ? "（群组）" : ""}`;
              return (
                <span className="crumb-machine" data-lf-machine-wrap="true">
                  <span className="crumb-machine-text" data-lf-machine-text="true" aria-hidden="true">{label}</span>
                  <select
                    className="crumb-select"
                    data-lf-machine-selector="true"
                    aria-label="选择机器"
                    title={`机器 / ${label} · 切换`}
                    value={props.machineKey}
                    onChange={(event) => props.onSelectMachine(event.target.value)}
                  >
                    {props.machineOptions.map((option) => (
                      <option key={option.key} value={option.key}>
                        {option.name}
                        {option.remote ? "（群组）" : ""}
                      </option>
                    ))}
                  </select>
                </span>
              );
            })()}
            {task !== null ? (
              <>
                <span className="cd" aria-hidden="true" />
                <span>任务</span>
                <span className="slash" aria-hidden="true">/</span>
                <button
                  type="button"
                  className="crumb-task"
                  data-lf-task-chip="true"
                  data-lf-task-picker="true"
                  aria-haspopup="menu"
                  aria-expanded={taskMenuOpen}
                  title={`${C.task} / ${task.title || C.untitledTask} · 切换任务`}
                  onClick={() => setTaskMenuOpen((open) => !open)}
                >
                  {task.title || C.untitledTask}
                </button>
              </>
            ) : props.remote ? (
              <>
                <span className="cd" aria-hidden="true" />
                <b>只读观察</b>
              </>
            ) : null}
          </nav>
          {task !== null && (
            <span className="tmode" data-lf-tmode="true">
              <svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
                <rect x="3" y="4" width="18" height="13" rx="2" />
                <path d="M8 21h8M12 17v4" strokeLinecap="round" />
              </svg>
              {props.remote ? C.observe : C.aiMode}
            </span>
          )}
        </div>
        <div className="tr">
          <span className="pchip" data-lf-local-chip="true">
            <i aria-hidden="true" />
            Local
          </span>
          {groupChip !== null && (
            <button
              type="button"
              className={"pchip" + (props.groupChipWarn ? " warn" : "")}
              data-lf-group-chip="true"
              data-lf-group-state={props.groupState}
              title={groupChip}
              onClick={props.onOpenGroup}
            >
              {groupChip}
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" aria-hidden="true">
                <path d="M6 9l6 6 6-6" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </button>
          )}
          {task !== null && live.tone !== "none" && (
            <span className={"livechip " + liveClass} data-lf-live-chip="true" data-lf-live-tone={live.tone}>
              <span className="d" aria-hidden="true" />
              {live.text}
              {live.timer !== null && <b>{live.timer}</b>}
            </span>
          )}
          {showPause && (
            <button
              type="button"
              className="tbtn"
              data-lf-pause="true"
              disabled={!canPause || props.pauseBusy}
              title={canPause ? C.pauseAll : C.localOnlyAction}
              aria-label={canPause ? (pausedForTask ? C.resume : C.pause) : C.localOnlyAction}
              onClick={props.onTogglePause}
            >
              {pausedForTask ? <IconPlay /> : <IconPause />}
              <span>{pausedForTask ? C.resume : C.pause}</span>
            </button>
          )}
          <button
            type="button"
            className="avatar"
            data-lf-avatar="true"
            aria-label="账户与菜单"
            aria-haspopup="menu"
            aria-expanded={accountOpen}
            onClick={() => setAccountOpen((open) => !open)}
          >
            S
          </button>
        </div>
      </header>
      {taskMenuOpen && (
        <>
          <div className="d-pop-backdrop" onClick={() => setTaskMenuOpen(false)} />
          <div className="d-pop task-menu" role="menu" aria-label="切换 AI 任务" data-lf-task-menu="true">
            <h4>AI 任务</h4>
            {taskChoices.length === 0 && <div className="d-menu-note">还没有任务</div>}
            {taskChoices.map((entry) => (
              <button
                key={entry.id}
                type="button"
                role="menuitemradio"
                aria-checked={entry.id === task?.id}
                data-lf-task-pick={entry.id}
                onClick={() => {
                  setTaskMenuOpen(false);
                  props.onSelectTask(entry.id);
                }}
              >
                <span>{entry.title || C.untitledTask}</span>
                <span className="sub">{entry.origin === "auto" ? `${C.auto} · ` : ""}{C.taskState[entry.state]}</span>
              </button>
            ))}
          </div>
        </>
      )}
      {accountOpen && (
        <>
          <div className="d-pop-backdrop" onClick={() => setAccountOpen(false)} />
          <div className="d-pop right" role="menu" aria-label="账户与菜单" data-lf-account-menu="true">
            <h4>本机与群组</h4>
            <button type="button" role="menuitem" onClick={() => { setAccountOpen(false); props.onOpenMCP(); }}>
              <span>AI 接入与令牌</span>
              <span className="sub">MCP</span>
            </button>
            <button type="button" role="menuitem" onClick={() => { setAccountOpen(false); props.onOpenGroupPanel(); }}>
              <span>群组面板</span>
              <span className="sub">{props.hasGroup ? "成员 / 邀请" : "加入或创建"}</span>
            </button>
            {props.hasGroup && (
              <button type="button" role="menuitem" data-lf-open-fleet="true" onClick={() => { setAccountOpen(false); props.onOpenFleet("overview"); }}>
                <span>群组总览与 Fleet</span>
                <span className="sub">只读</span>
              </button>
            )}
            <hr />
            <button type="button" role="menuitem" onClick={() => { setAccountOpen(false); props.onRefresh(); }}>
              <span>重新读取群组状态</span>
            </button>
            <button type="button" role="menuitem" onClick={() => { setAccountOpen(false); props.onReloadTasks(); }}>
              <span>重新读取 AI 任务</span>
            </button>
          </div>
        </>
      )}
    </>
  );
}

/* ── Rail + More menu ────────────────────────────────────────────────────────────────────── */

function DRail(props: DWorkbenchProps) {
  const [moreOpen, setMoreOpen] = useState(false);
  const { task, hasGroup } = props;
  const close = () => setMoreOpen(false);
  return (
    <>
      <nav className="rail" data-lf-rail="true" aria-label="主导航">
        <button type="button" className="ricon" data-lf-rail-btn="ai" title="AI 接入" aria-label="AI 接入" onClick={props.onOpenMCP}>
          <IconSparkle />
        </button>
        <button type="button" className="ricon" data-lf-rail-btn="group" title={hasGroup ? "群组与 Fleet" : "群组"} aria-label="群组" onClick={props.onOpenGroup}>
          <IconChat />
        </button>
        <button type="button" className="ricon on" data-lf-rail-btn="workbench" aria-current="page" title="AI 操作台" aria-label="AI 操作台" onClick={props.onRailHome}>
          <IconTerminal />
        </button>
        <button
          type="button"
          className="ricon"
          data-lf-rail-btn="mission"
          title={task !== null ? C.windowOverview : "机器工具"}
          aria-label={task !== null ? C.windowOverview : "机器工具"}
          onClick={() => {
            if (task !== null) props.onOpenMission();
            else props.onOpenTools();
          }}
        >
          <IconGrid />
        </button>
        <button type="button" className="ricon" data-lf-rail-btn="settings" title="接入与策略" aria-label="接入与策略" onClick={props.onOpenMCP}>
          <IconGear />
        </button>
        <span className="grow" />
        <button
          type="button"
          className="ricon"
          data-lf-rail-btn="more"
          title="更多窗口与页面"
          aria-label="更多窗口与页面"
          aria-haspopup="menu"
          aria-expanded={moreOpen}
          onClick={() => setMoreOpen((open) => !open)}
        >
          <IconMore />
        </button>
      </nav>
      {moreOpen && (
        <>
          <div className="d-pop-backdrop" onClick={close} />
          <div className="d-pop rail" role="menu" aria-label="更多窗口与页面" data-lf-more-menu="true">
            <h4>窗口</h4>
            <button type="button" role="menuitem" data-lf-more-window="browser" onClick={() => { close(); props.onFocusWindow("browser"); }}>
              <span>Browser 浏览器窗口</span>
              <span className="sub">观察画面</span>
            </button>
            <button type="button" role="menuitem" data-lf-more-window="terminal" onClick={() => { close(); props.onFocusWindow("terminal"); }}>
              <span>Terminal 终端窗口</span>
              <span className="sub">观察 / 本机会话</span>
            </button>
            <button type="button" role="menuitem" data-lf-more-window="files" onClick={() => { close(); props.onFocusWindow("files"); }}>
              <span>Files 文件窗口</span>
            </button>
            <button type="button" role="menuitem" data-lf-more-window="runs" onClick={() => { close(); props.onFocusWindow("runs"); }}>
              <span>Runs 运行窗口</span>
            </button>
            <button type="button" role="menuitem" data-lf-more-window="screen" onClick={() => { close(); props.onFocusWindow("screen"); }}>
              <span>Screen 屏幕窗口</span>
            </button>
            <hr />
            <h4>本机页面</h4>
            <button type="button" role="menuitem" data-lf-open-mcp="true" onClick={() => { close(); props.onOpenMCP(); }}>
              <span>AI 接入 (MCP)</span>
              <span className="sub">令牌 / 端点</span>
            </button>
            <button type="button" role="menuitem" data-lf-open-group-panel="true" onClick={() => { close(); props.onOpenGroupPanel(); }}>
              <span>群组面板</span>
            </button>
            <button type="button" role="menuitem" data-lf-open-tools="true" onClick={() => { close(); props.onOpenTools(); }}>
              <span>工具 · Tools</span>
            </button>
            <button type="button" role="menuitem" data-lf-open-system="true" onClick={() => { close(); props.onOpenSystem(); }}>
              <span>机器 · Machine</span>
              <span className="sub">系统与健康</span>
            </button>
            {hasGroup && (
              <>
                <hr />
                <h4>群组 Fleet（只读）</h4>
                <button type="button" role="menuitem" data-lf-open-fleet="overview" onClick={() => { close(); props.onOpenFleet("overview"); }}>
                  <span>总览 · Overview</span>
                </button>
                <button type="button" role="menuitem" data-lf-open-fleet="machines" onClick={() => { close(); props.onOpenFleet("machines"); }}>
                  <span>设备 · Machines</span>
                </button>
                <button type="button" role="menuitem" data-lf-open-fleet="activity" onClick={() => { close(); props.onOpenFleet("activity"); }}>
                  <span>动态 · Activity</span>
                </button>
                <button type="button" role="menuitem" data-lf-open-fleet="access" onClick={() => { close(); props.onOpenFleet("access"); }}>
                  <span>接入与令牌 · Access</span>
                </button>
              </>
            )}
          </div>
        </>
      )}
    </>
  );
}

/* ── Approval box inside an amber step ───────────────────────────────────────────────────── */

function ApprovalBox(props: {
  approval: AiApproval;
  nowMs: number;
  taskState: AiTaskState;
  remote: boolean;
  feedLive: boolean;
  busy: boolean;
  error: DDecisionError | null;
  onDecide: (approval: AiApproval, decision: "allow_once" | "deny") => void;
  onRetryDecision: (approval: AiApproval, decision: "allow_once" | "deny") => void;
}) {
  const { approval } = props;
  const view = aiApprovalView(approval, {
    targetLocal: !props.remote,
    nowMs: props.nowMs,
    feedLive: props.feedLive,
    taskState: props.taskState
  });
  const cmd = dTerminalCommand(approval.argsSummary);
  const note = dApprovalNote(approval, view.remainingSeconds, cmd.command);
  const isTerminal = approval.tool.startsWith("terminal.");
  const disabled = !view.actionable || props.busy;
  const blockedWord =
    view.blockedBy === "remote"
      ? C.remoteReadOnly
      : view.blockedBy === "offline"
        ? C.offlineDecision
        : view.blockedBy === "expired" || view.state === "expired"
          ? C.expiredSync
          : view.blockedBy === "handed_over"
            ? C.handedOverPause
            : view.blockedBy === "task_ended"
              ? C.taskEndedNote
              : null;
  const error = props.error !== null && props.error.approvalId === approval.approvalId ? props.error : null;
  return (
    <div
      className="approval-d"
      data-lf-approval={approval.approvalId}
      data-lf-approval-state={view.state}
      data-lf-approval-actionable={view.actionable ? "true" : "false"}
      data-lf-approval-tool={approval.tool}
    >
      {isTerminal ? (
        <div className="cmd" data-lf-approval-args="true">
          {cmd.command !== "" ? cmd.command : approval.argsSummary || approval.tool}
          {cmd.cwd !== null && <span>cwd {cmd.cwd}</span>}
        </div>
      ) : (
        <div className="cmd cmd-plain" data-lf-approval-args="true">
          {approval.argsSummary || aiCallTitle(approval.tool, approval.argsSummary)}
        </div>
      )}
      <div className="approve-actions">
        {view.actionable && (
          <>
            <button
              type="button"
              className="mini dark"
              data-lf-approval-allow="true"
              disabled={disabled}
              onClick={() => props.onDecide(approval, "allow_once")}
            >
              {props.busy ? C.deciding : C.allowOnce}
            </button>
            <button
              type="button"
              className="mini ghost"
              data-lf-approval-deny="true"
              disabled={disabled}
              onClick={() => props.onDecide(approval, "deny")}
            >
              {C.deny}
            </button>
          </>
        )}
        <span className="approve-note" data-lf-approval-note="true">
          {view.state === "pending" || view.state === "expired" ? `预计 ${Math.max(1, Math.round(view.remainingMs / 1000))}s · ` : ""}
          {view.state === "expired" ? C.expiredShort : note.readonly ? note.text : note.text}
        </span>
      </div>
      {blockedWord !== null && view.state !== "expired" && (
        <div className="decide-blocked" data-lf-approval-blocked={view.blockedBy ?? ""}>{blockedWord}</div>
      )}
      {view.state === "expired" && <div className="decide-blocked" data-lf-approval-blocked="expired">{C.expiredSync}</div>}
      {!isTerminal && approval.argsSummary !== "" && (
        <div className="decide-immutable">{C.immutableNote}</div>
      )}
      {error !== null && (
        <div className="decide-error" role="alert" data-lf-approval-error="true">
          {error.text}
          {error.retry && (
            <button type="button" className="linkbtn" data-lf-approval-retry="true" onClick={() => props.onRetryDecision(approval, error.decision)}>
              {C.resend}
            </button>
          )}
        </div>
      )}
    </div>
  );
}

/* ── Ops sidebar ─────────────────────────────────────────────────────────────────────────── */

function stepDetailArg(call: AiCallView): string {
  const raw = call.call.argsSummary.trim().split(" · ")[0] ?? "";
  return raw === "" ? call.tool : raw;
}

function DStepRow(props: {
  step: AiStepView;
  index: number;
  wb: DWorkbenchProps;
  filterActive: boolean;
}) {
  const { step, wb } = props;
  const cls = stepClassOf(step.state);
  const waitingCall = step.calls.find((call) => call.state === "waiting") ?? null;
  const runningCall = step.calls.find((call) => call.state === "running") ?? null;
  const lastCall = step.calls.length > 0 ? step.calls[step.calls.length - 1]! : null;
  const headCall = waitingCall ?? runningCall ?? lastCall;
  const pendingApproval = waitingCall !== null
    ? wb.pendingApprovals.find(
        (approval) =>
          (waitingCall.approvalId !== null && approval.approvalId === waitingCall.approvalId) ||
          (approval.call !== null && approval.call === waitingCall.trace)
      ) ?? null
    : null;
  const duration = cls === "done" ? dStepDuration(step) : null;
  const timeText = cls === "done" ? duration ?? "" : cls === "active" ? C.callState.running : cls === "approve" ? null : cls === "failed" ? C.callState.failed : C.stepState.pending;
  return (
    <div
      className={`step ${cls}`}
      data-lf-step={step.index}
      data-lf-step-state={step.state}
      data-lf-step-wrap="true"
    >
      <div className="step-ico" aria-hidden="true">
        {cls === "done" ? <IconCheck /> : cls === "active" ? <span className="spinner" /> : cls === "approve" ? "!" : cls === "failed" ? "×" : String(step.index + 1)}
      </div>
      <div className="step-main">
        <div className="step-row">
          <span className="step-title">{step.title}</span>
          {cls === "approve" ? (
            <span className="tag amber">{pendingApproval !== null ? C.pendingTag : C.callState.expired}</span>
          ) : cls === "failed" ? (
            <span className="tag red">{lastCall !== null ? C.callState[lastCall.state] : C.stepState.failed}</span>
          ) : (
            <span className="step-time">{timeText}</span>
          )}
          {cls === "active" && runningCall !== null && !wb.remote && (
            <button
              type="button"
              className="linkbtn step-cancel"
              data-lf-cancel-call={runningCall.trace}
              disabled={wb.cancellingTrace === runningCall.trace}
              title={C.cancelCall}
              onClick={() => wb.onCancelCall(runningCall.trace)}
            >
              {wb.cancellingTrace === runningCall.trace ? C.cancellingCall : C.cancelCall}
            </button>
          )}
        </div>
        {headCall !== null && (
          <div className="step-meta">
            <code>{headCall.tool}</code> {dCallMeta(headCall)}
          </div>
        )}
        {cls === "active" && runningCall !== null && (
          <div className="step-detail" data-lf-call={runningCall.trace} data-lf-call-state={runningCall.state}>
            AI 正在页面内执行 {stepDetailArg(runningCall)}，并等待页面响应。敏感输入只在本机内使用，<b>不写入操作日志</b>。
          </div>
        )}
        {cls === "failed" && lastCall !== null && lastCall.refusal !== null && (
          <div className="step-detail">{lastCall.refusal}</div>
        )}
        {cls === "approve" && waitingCall !== null && (
          <>
            {pendingApproval !== null ? (
              <ApprovalBox
                approval={pendingApproval}
                nowMs={wb.nowMs}
                taskState={wb.task!.state}
                remote={wb.remote}
                feedLive={wb.feedLive}
                busy={wb.decidingApprovalId === pendingApproval.approvalId}
                error={wb.decisionError}
                onDecide={wb.onDecide}
                onRetryDecision={wb.onRetryDecision}
              />
            ) : (
              <div className="decide-blocked" data-lf-approval-missing="true">{C.expiredSync}</div>
            )}
            {wb.cancelError !== null && wb.cancelError.trace === waitingCall.trace && (
              <div className="decide-error" role="alert">{wb.cancelError.text}</div>
            )}
          </>
        )}
      </div>
    </div>
  );
}

function DCallCard(props: { call: AiCallView; wb: DWorkbenchProps }) {
  const { call, wb } = props;
  const cls = callClassOf(call);
  const pendingApproval = call.state === "waiting"
    ? wb.pendingApprovals.find(
        (approval) =>
          (call.approvalId !== null && approval.approvalId === call.approvalId) ||
          (approval.call !== null && approval.call === call.trace)
      ) ?? null
    : null;
  return (
    <div
      className={`step ${cls}`}
      data-lf-step={call.call.planStep ?? 0}
      data-lf-step-state={call.state}
      data-lf-call={call.trace}
      data-lf-call-state={call.state}
    >
      <div className="step-ico" aria-hidden="true">
        {cls === "done" ? <IconCheck /> : cls === "active" ? <span className="spinner" /> : cls === "approve" ? "!" : cls === "failed" ? "×" : "·"}
      </div>
      <div className="step-main">
        <div className="step-row">
          <span className="step-title">{call.title}</span>
          {cls === "approve" ? (
            <span className="tag amber">{pendingApproval !== null ? C.pendingTag : C.callState.expired}</span>
          ) : cls === "failed" ? (
            <span className="tag red">{C.callState[call.state]}</span>
          ) : (
            <span className="step-time">{formatCallTime(call)}</span>
          )}
          {cls === "active" && !wb.remote && (
            <button
              type="button"
              className="linkbtn step-cancel"
              data-lf-cancel-call={call.trace}
              disabled={wb.cancellingTrace === call.trace}
              onClick={() => wb.onCancelCall(call.trace)}
            >
              {wb.cancellingTrace === call.trace ? C.cancellingCall : C.cancelCall}
            </button>
          )}
        </div>
        <div className="step-meta">
          <code>{call.tool}</code> {dCallMeta(call)}
        </div>
        {cls === "active" && (
          <div className="step-detail">
            AI 正在页面内执行 {stepDetailArg(call)}，并等待页面响应。敏感输入只在本机内使用，<b>不写入操作日志</b>。
          </div>
        )}
        {cls === "approve" && pendingApproval !== null && (
          <ApprovalBox
            approval={pendingApproval}
            nowMs={wb.nowMs}
            taskState={wb.task!.state}
            remote={wb.remote}
            feedLive={wb.feedLive}
            busy={wb.decidingApprovalId === pendingApproval.approvalId}
            error={wb.decisionError}
            onDecide={wb.onDecide}
            onRetryDecision={wb.onRetryDecision}
          />
        )}
        {wb.cancelError !== null && wb.cancelError.trace === call.trace && (
          <div className="decide-error" role="alert">{wb.cancelError.text}</div>
        )}
      </div>
    </div>
  );
}

function DOps(props: DWorkbenchProps) {
  const { task, view, history } = props;
  const [filter, setFilter] = useState<DOpsFilter>("all");
  useEffect(() => {
    setFilter("all");
  }, [task?.id]);
  if (task === null || view === null) {
    return (
      <aside className="ops" data-lf-ops="true" aria-label="AI 操作">
        <div className="ops-head">
          <div className="ops-title">
            {C.ops} <span className={"live-dot off"}><i />{props.tasksState === "failed" ? C.offline : C.live}</span>
          </div>
          <button type="button" className="otoggle" aria-label={C.collapse} title={C.collapse} onClick={props.onToggleOps}>
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true"><path d="M4 7h16M4 12h16M4 17h10" strokeLinecap="round" /></svg>
          </button>
        </div>
        <div className="ops-empty" data-lf-ops-empty="true">
          <h3>{C.empty}</h3>
          <p data-lf-ops-remote={props.remote ? "true" : undefined}>
            {props.remote
              ? props.tasksState === "failed"
                ? "远程任务列表读取失败；请确认目标机器在线后重试。"
                : props.tasksState === "connecting"
                  ? "正在读取远程只读任务…"
                  : "此机器当前没有 AI 任务。只读观察会在这里列出远程任务；暂停、接管与确认只在目标机器的本机页面操作。"
              : props.tasksState === "failed"
                ? C.feedFailed
                : props.tasksState === "connecting"
                  ? C.loading
                  : C.emptyHint}
          </p>
          {props.tasksState === "failed" && (
            <div className="ops-notice error" role="alert">
              {props.remote ? "远程任务列表读取失败" : C.feedFailed}
              <button type="button" onClick={props.onReloadTasks}>{C.retry}</button>
            </div>
          )}
          {props.recentTasks.length > 0 && (
            <div className="recent" data-lf-recent-tasks="true">
              <b>{props.remote ? "此机器的 AI 任务（只读）" : C.recent}</b>
              {props.recentTasks.slice(0, 4).map((entry) => (
                <button key={entry.id} type="button" data-lf-recent-task={entry.id} onClick={() => props.onSelectTask(entry.id)}>
                  <span>{entry.title || C.untitledTask}</span>
                  <span className="st">{C.taskState[entry.state]}</span>
                </button>
              ))}
            </div>
          )}
          {!props.remote && (
            <button type="button" className="linkbtn" data-lf-view-access="true" onClick={props.onOpenMCP}>
              {C.viewAccess}
            </button>
          )}
        </div>
      </aside>
    );
  }

  const counts = dOpsCounts(view);
  const plan = dPlanDisplay(view);
  const nextNote = dNextStepNote(view);
  const liveText =
    task.state === "handed_over"
      ? C.youTookOver
      : task.state !== "running"
        ? C.taskState[task.state]
        : props.remote
          ? C.observe
        : props.pausedForTask
          ? C.aiPaused
          : props.liveStatus === "detached"
            ? C.aiDetached
            : C.live;
  const liveTone =
    task.state === "handed_over"
      ? "ink"
      : task.state !== "running"
        ? "off"
        : props.remote
          ? "off"
        : props.pausedForTask
          ? "paused"
          : props.liveStatus === "detached"
            ? "off"
            : "";
  const showTakeover = task.state === "running" && !props.remote;
  const showHandback = task.state === "handed_over" && !props.remote;
  const inflight = props.takeover.inflight;
  const filteredSteps = dFilteredSteps(view, filter);
  const filteredCards = dFilteredCards(view, filter);
  const historyRows = history.slice(0, 4);
  return (
    <aside className={"ops" + (props.opsOpen ? "" : " ops-closed")} data-lf-ops="true" aria-label="AI 操作">
      <div className="ops-head">
        <div className="ops-title">
          {C.ops}{" "}
          <span className={"live-dot " + liveTone} data-lf-ops-live={liveTone || "live"}>
            <i />
            {liveText}
          </span>
        </div>
        <button type="button" className="otoggle" aria-label={C.collapse} title={C.collapse} onClick={props.onToggleOps} data-lf-ops-toggle="true">
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true"><path d="M4 7h16M4 12h16M4 17h10" strokeLinecap="round" /></svg>
        </button>
      </div>
      <div className="ops-sub" data-lf-ops-sub="true">
        {C.taskTitle(task.title || C.untitledTask)} · {view.summary}
      </div>
      {task.aiDetached && task.state === "running" && !props.remote && (
        <div className="ops-notice" data-lf-detached-note="true">{C.detachedNote}</div>
      )}
      {(task.state === "completed" || task.state === "aborted" || task.state === "expired") && (
        <div className="ops-notice" data-lf-ended-note="true">{C.taskEndedNote}</div>
      )}
      <div className="chips" role="group" aria-label="按窗口筛选">
        {(
          [
            ["all", "全部", counts.all],
            ["browser", "浏览器", counts.browser],
            ["terminal", "终端", counts.terminal],
            ["files", "文件", counts.files]
          ] as [DOpsFilter, string, number][]
        ).map(([key, label, count]) => (
          <button
            key={key}
            type="button"
            className={"chip" + (filter === key ? " on" : "")}
            data-lf-ops-filter={key}
            aria-pressed={filter === key}
            onClick={() => setFilter(key)}
          >
            {label} <span className="n">{count}</span>
          </button>
        ))}
      </div>

      {props.pauseError !== null && task.state === "running" && (
        <div className="ops-notice error" role="alert" data-lf-pause-error="true">
          {props.pauseError}
          <button type="button" data-lf-pause-retry="true" onClick={props.onTogglePause}>{C.retry}</button>
        </div>
      )}
      {props.handbackError !== null && task.state === "handed_over" && (
        <div className="ops-notice error" role="alert" data-lf-handback-error="true">
          {props.handbackError}
          <button type="button" data-lf-handback-retry="true" onClick={props.onHandback}>{C.retry}</button>
        </div>
      )}
      {props.takeover.error !== null && <div className="ops-notice error" role="alert" data-lf-takeover-error="true">
        {props.takeover.error}
        <button type="button" data-lf-takeover-retry="true" onClick={props.onTakeover}>{C.retry}</button>
      </div>}
      {inflight.length > 0 && task.state === "running" && (
        <div className="ops-notice" data-lf-takeover-inflight="true">
          <b>{C.waitInflight}</b>
          <div className="takeover-calls">
            {inflight.map((call) => (
              <code key={call.trace}>{call.tool}</code>
            ))}
          </div>
          <div className="takeover-actions">
            <button type="button" className="mini dark" data-lf-takeover-cancel="true" disabled={props.takeover.busy} onClick={props.onCancelInflightTakeover}>
              {props.takeover.busy ? C.takingOver : C.cancelAndTakeover}
            </button>
            <button type="button" className="mini ghost" data-lf-takeover-wait="true" disabled={props.takeover.busy} onClick={props.onWaitRetryTakeover}>
              {C.retryWait}
            </button>
          </div>
        </div>
      )}

      <div className="steps">
        {view.hasPlan ? (
          filteredSteps.length === 0 ? (
            <div className="ops-notice" data-lf-ops-filter-empty="true">此分类暂无调用</div>
          ) : (
            filteredSteps.map((step) => <DStepRow key={step.index} step={step} index={step.index} wb={props} filterActive={filter !== "all"} />)
          )
        ) : filteredCards.length === 0 ? (
          <div className="ops-notice" data-lf-ops-filter-empty="true">此分类暂无调用</div>
        ) : (
          filteredCards.map((call) => <DCallCard key={call.trace} call={call} wb={props} />)
        )}
        {view.hasPlan &&
          view.unplanned.length > 0 &&
          (filter === "all" || view.unplanned.some((call) => {
            const bucket = call.window;
            return bucket === filter;
          })) &&
          view.unplanned.map((call) => <DCallCard key={`unplanned-${call.trace}`} call={call} wb={props} />)}
      </div>

      {view.hasPlan && plan !== null && (
        <div className="plan" data-lf-plan="true">
          <div className="plan-title">
            {C.planTitle} <span data-lf-plan-progress="true">{plan.handled} / {plan.total}</span>
          </div>
          <div className="plan-bar" role="progressbar" aria-valuemin={0} aria-valuemax={plan.total} aria-valuenow={plan.handled} aria-label={C.planTitle}>
            <i style={{ width: `${plan.pct}%` }} />
          </div>
          {nextNote !== null && <div className="plan-note" data-lf-plan-next="true">{nextNote}</div>}
        </div>
      )}

      {historyRows.length > 0 && (
        <div className="hist" data-lf-approval-history="true">
          <div className="hist-title">{C.historyTitle}</div>
          {historyRows.map((approval) => {
            const title = approval.argsSummary !== "" ? approval.argsSummary : aiCallTitle(approval.tool, approval.argsSummary);
            return (
              <div key={approval.approvalId} className="hist-row" data-lf-history-approval={approval.approvalId}>
                <span>
                  <span className="h-tool">{approval.tool}</span>
                  {title}
                </span>
                <span className={`h-state ${approval.state}`}>
                  {approvalStateWord(approval.state)} · {dClockSeconds(approval.decidedAtMs ?? approval.createdAtMs)}
                </span>
              </div>
            );
          })}
        </div>
      )}

      <div className="ops-foot">
        {showTakeover && (
          <div className="actions">
            <button
              type="button"
              className="btn"
              data-lf-ops-pause="true"
              disabled={props.pauseBusy || props.remote || task.aiDetached}
              onClick={props.onTogglePause}
            >
              {props.pausedForTask ? <IconPlay /> : <IconPause />}
              {props.pausedForTask ? C.resume : C.pause}
            </button>
            <button
              type="button"
              className="btn dark"
              data-lf-takeover="true"
              disabled={props.takeover.busy || props.takeover.inflight.length > 0}
              onClick={props.onTakeover}
              title={C.takeover}
            >
              <IconHand />
              {props.takeover.busy ? C.takingOver : C.takeover}
            </button>
          </div>
        )}
        {showHandback && (
          <div className="actions">
            <button
              type="button"
              className="btn dark"
              data-lf-handback="true"
              disabled={props.handbackBusy}
              onClick={props.onHandback}
            >
              {props.handbackBusy ? C.handbackPending : C.handback}
            </button>
            <button
              type="button"
              className="btn"
              data-lf-end-task="true"
              onClick={props.onOpenEnd}
            >
              {C.endTask}
            </button>
          </div>
        )}
        {showTakeover && (
          <div className="hint">
            {C.takeoverHint.split("Esc")[0]}
            <kbd>Esc</kbd>
            {C.takeoverHint.split("Esc")[1]}
            <button type="button" className="linkbtn end-link" data-lf-end-task="true" onClick={props.onOpenEnd}>
              {C.endTask}
            </button>
          </div>
        )}
        {showHandback && <div className="hint">交还后 AI 恢复操作 · 任务保持在你手中直到交还</div>}
        {props.remote && task.state === "running" && (
          <div className="hint" data-lf-remote-readonly-hint="true">只读观察 · 暂停、接管、交还、结束与确认只在目标机器的本机页面操作</div>
        )}
        {!showTakeover && !showHandback && !(props.remote && task.state === "running") && (
          <div className="hint" data-lf-task-ended-hint="true">{C.taskEndedNote}</div>
        )}
      </div>
    </aside>
  );
}

/* ── Stage: observation windows, Mission Control, Dock ───────────────────────────────────── */

function ObsPlaceholder(props: { title: string; note: string; dark?: boolean; retry?: (() => void) | null; action?: ReactNode }) {
  if (props.dark === true) {
    return (
      <div className="obs-placeholder" data-lf-obs-placeholder="true" role="status">
        <b>{props.title}</b>
        <span>{props.note}</span>
        {props.retry !== undefined && props.retry !== null && (
          <button type="button" data-lf-observe-retry="true" onClick={props.retry}>{C.retry}</button>
        )}
        {props.action}
      </div>
    );
  }
  return (
    <div className="obs-empty" data-lf-obs-placeholder="true" role="status">
      <div className="ph-ico" aria-hidden="true">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8"><rect x="3.5" y="4.5" width="17" height="13" rx="2.2" /><path d="M8 21h8M12 17.5v3.5" strokeLinecap="round" /></svg>
      </div>
      <b>{props.title}</b>
      <span>{props.note}</span>
      {props.retry !== undefined && props.retry !== null && (
        <button type="button" className="obs-retry" data-lf-observe-retry="true" onClick={props.retry}>{C.retry}</button>
      )}
      {props.action}
    </div>
  );
}

function TerminalLines(props: { text: string; limit?: number }) {
  const lines = props.text.replace(/\r/g, "").split("\n");
  while (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  const limit = props.limit ?? 12;
  const shown = lines.slice(Math.max(0, lines.length - limit));
  return (
    <div className="obs-lines" data-lf-obs-text="true">
      {shown.map((line, index) => {
        const segments = dTerminalSegments(line);
        return (
          <div className={`tline${line.length > 90 ? " wrap" : ""}`} key={index}>
            {segments.map((segment, segIndex) => (
              <span key={segIndex} className={segment.cls}>{segment.text}</span>
            ))}
          </div>
        );
      })}
    </div>
  );
}

function DStage(props: DWorkbenchProps) {
  const { task, view, observation, nowMs, focusedWindow } = props;
  const [frameNow, setFrameNow] = useState(nowMs);
  useEffect(() => setFrameNow(nowMs), [nowMs]);
  const pendingApprovals = props.pendingApprovals;
  const terminalApproval = pendingApprovals.find(
    (approval) => approval.state === "pending" && approval.tool.startsWith("terminal.")
  ) ?? null;
  const plan = dPlanDisplay(view);
  const order = ["browser", "terminal", "files", "runs"] as const;
  const tabLabel = (window: AiWindowKind): string =>
    window === "browser" ? C.windowTabs.browser : window === "terminal" ? C.windowTabs.terminal : window === "files" ? C.windowTabs.files : window === "runs" ? C.windowTabs.runs : C.windowTabs.screen;
  const subLabel = (() => {
    if (task === null) return props.remote ? "只读观察" : "本机会话";
    if (props.remote) {
      if (plan !== null) return `${tabLabel(focusedWindow)} · 只读观察 · ${C.stepOf(plan.handled, plan.total)}`;
      if (view !== null) return `${tabLabel(focusedWindow)} · 只读观察 · ${C.callsExecuted(view.executedCalls)}`;
      return `${tabLabel(focusedWindow)} · 只读观察`;
    }
    if (plan !== null) return `${tabLabel(focusedWindow)} · ${C.stepOf(plan.handled, plan.total)}`;
    if (view !== null) return `${tabLabel(focusedWindow)} · ${C.callsExecuted(view.executedCalls)}`;
    return tabLabel(focusedWindow);
  })();

  // Observation slots (read-only).
  const browserPrimary = task !== null ? observePrimaryBrowser(observation) : null;
  const terminalPrimary = task !== null ? observePrimaryTerminal(observation) : null;
  const taskEnded = task !== null && (task.state === "completed" || task.state === "aborted" || task.state === "expired");
  const handedOver = task !== null && task.state === "handed_over";
  const browserSlot = task !== null
    ? dFrameSlot({
        observation,
        sessionId: browserPrimary?.sessionId ?? null,
        endedReason: observation.endedReason,
        nowMs: frameNow,
        liveSinceMs: props.observeLiveSinceMs,
        taskEnded,
        taskHandedOver: handedOver
      })
    : null;
  const terminalSlot = task !== null
    ? dFrameSlot({
        observation,
        sessionId: terminalPrimary?.sessionId ?? null,
        endedReason: observation.endedReason,
        nowMs: frameNow,
        liveSinceMs: props.observeLiveSinceMs,
        taskEnded,
        taskHandedOver: handedOver
      })
    : null;
  const terminalOrdinal = terminalPrimary?.ordinal ?? 1;
  const terminalCommand = dTerminalTitleCommand(task, pendingApprovals);
  const browserTitle = task !== null ? dBrowserTitle(task) : "";
  const address = task !== null ? dBrowserAddress(task) : { host: "", path: "", page: "" };

  const paused = props.pausedForTask;
  const browserPill = (() => {
    if (task === null) return null;
    if (handedOver) return { text: C.youTookOver, cls: "green" };
    if (task.state !== "running") return { text: C.taskState[task.state], cls: "" };
    if (props.remote) return { text: C.observe, cls: "blue" };
    if (paused) return { text: C.aiPaused, cls: "amber" };
    return { text: C.aiActive, cls: "blue" };
  })();
  const terminalPill = (() => {
    if (task === null) return null;
    if (handedOver) return { text: C.youTookOver, cls: "green" };
    if (task.state !== "running") return { text: C.taskState[task.state], cls: "" };
    if (terminalApproval !== null) return { text: C.nextStepPendingTag, cls: "amber" };
    if (props.remote) return { text: C.observe, cls: "blue" };
    if (paused) return { text: C.aiPaused, cls: "amber" };
    return { text: C.aiActive, cls: "blue" };
  })();

  const activeCall =
    view?.cards.find((call) => call.state === "running") ??
    view?.cards.find((call) => call.state === "waiting") ??
    view?.cards[view.cards.length - 1] ??
    null;
  const elapsedText = task !== null
    ? aiElapsedClock(aiElapsedMs(task.startedAtMs, task.state === "running" ? nowMs : task.endedAtMs ?? nowMs))
    : "";
  const browserLabel = task !== null ? (browserSlot?.ended === true ? `${C.observeBrowser} · ${C.sessionEnded}` : C.observeBrowser) : undefined;
  const terminalReadOnly = task !== null && !handedOver;
  const terminalLabel = terminalReadOnly ? C.observeTerminal(terminalOrdinal) : C.terminalSession(terminalOrdinal);
  const terminalInteractive = (task === null || handedOver) && props.interactiveTerminal !== null;
  const browserInteractive = handedOver && props.interactiveBrowser !== null;

  const browserPage = (() => {
    if (browserInteractive) {
      return (
        <div className="page obs-page interactive-page" data-lf-interactive="browser">
          {props.interactiveBrowser}
        </div>
      );
    }
    if (task === null) {
      if (props.remote) {
        return (
          <div className="page obs-page" data-lf-obs="browser" data-lf-obs-placeholder-kind="remote">
            <ObsPlaceholder
              title={C.observe}
              note="此机器当前没有 AI 任务 · 有任务时这里显示远程 Browser 只读观察画面"
            />
          </div>
        );
      }
      return (
        <div className="page obs-page" data-lf-obs="browser" data-lf-obs-placeholder-kind="empty">
          <ObsPlaceholder
            title={C.noFrame}
            note="当前没有 AI 任务 · 等待 AI 接入后显示只读观察画面"
            action={<button type="button" className="obs-retry" data-lf-browser-access="true" onClick={props.onOpenMCP}>{C.viewAccess}</button>}
          />
        </div>
      );
    }
    if (browserSlot !== null && browserSlot.frame !== null && browserSlot.frame.frame !== null && browserSlot.frame.frame.format === "image" && browserSlot.frame.frame.data !== undefined) {
      const body = browserSlot.frame.frame;
      const src = `data:${body.mime ?? "image/png"};base64,${body.data ?? ""}`;
      return (
        <div className="page obs-page" data-lf-obs="browser" data-lf-obs-frame="image" data-lf-obs-session={browserPrimary?.sessionId ?? ""}>
          <div className="obs-badges" data-lf-observe-label="true"><i aria-hidden="true" />{C.observeBrowser} · 不接受输入</div>
          <img className="obs-frame" src={src} alt={`${C.observeBrowser} 画面`} draggable={false} />
          <span className="obs-status" data-lf-obs-updated="true">
            {browserSlot.note !== null ? `${browserSlot.note} · ` : ""}更新于 {dClockSeconds(browserSlot.frame.atMs ?? observation.updatedAtMs)}
          </span>
        </div>
      );
    }
    const ph = browserSlot?.placeholder ?? { kind: "waiting" as const, title: C.waitingFrame, note: C.observeNoInput };
    return (
      <div className="page obs-page" data-lf-obs="browser" data-lf-obs-placeholder-kind={ph.kind}>
        <ObsPlaceholder
          title={ph.title}
          note={ph.note}
          retry={ph.kind === "error" || ph.kind === "unavailable" ? props.onObserveRetry : undefined}
        />
      </div>
    );
  })();

  const terminalBody = (() => {
    if (terminalInteractive) {
      return (
        <div className="lf-win-body" data-lf-interactive="terminal">
          {props.interactiveTerminal}
        </div>
      );
    }
    if (task === null) {
      if (props.remote) {
        return (
          <div className="term-body" data-lf-obs="terminal" data-lf-obs-placeholder-kind="remote">
            <ObsPlaceholder dark title={C.observe} note="此机器当前没有 AI 任务 · 有任务时这里显示远程 Terminal 只读观察画面" />
          </div>
        );
      }
      return null;
    }
    if (terminalSlot !== null && terminalSlot.frame !== null && terminalSlot.frame.frame !== null && terminalSlot.frame.frame.format !== "image") {
      const frame = terminalSlot.frame.frame;
      const text = frame.text ?? frame.tail ?? "";
      return (
        <>
          <div className="obs-caption" data-lf-observe-label="true">
            <b>{C.observeTerminal(terminalOrdinal)}</b>
            <span>{terminalSlot.note !== null ? `${terminalSlot.note} · ` : ""}更新于 {dClockSeconds(terminalSlot.frame.atMs ?? observation.updatedAtMs)}</span>
          </div>
          <div className="term-body" data-lf-obs="terminal" data-lf-obs-frame="text">
            {text !== "" ? <TerminalLines text={text} /> : (
              <div className="obs-placeholder"><b>{C.waitingFrame}</b><span>{C.observeNoInput}</span></div>
            )}
          </div>
        </>
      );
    }
    const ph = terminalSlot?.placeholder ?? { kind: "waiting" as const, title: C.waitingFrame, note: C.observeNoInput };
    return (
      <div className="term-body" data-lf-obs="terminal" data-lf-obs-placeholder-kind={ph.kind}>
        <ObsPlaceholder
          dark
          title={ph.title}
          note={ph.note}
          retry={ph.kind === "error" || ph.kind === "unavailable" ? props.onObserveRetry : undefined}
        />
      </div>
    );
  })();

  const missionStepText = task === null
    ? "本机会话"
    : plan !== null
      ? C.stepOf(plan.handled, plan.total)
      : view !== null
        ? C.callsExecuted(view.executedCalls)
      : "";

  const remoteRunFrames = props.remote ? Object.values(observation.frames).filter((frame) => frame.kind === "run" || frame.kind === "runs") : [];
  const remoteRunsBody = remoteRunFrames.length > 0 ? (
    <>
      <div className="obs-caption" data-lf-observe-label="true">
        <b>{C.observe} · Runs</b>
        <span>更新于 {dClockSeconds(remoteRunFrames[remoteRunFrames.length - 1]?.atMs ?? observation.updatedAtMs)}</span>
      </div>
      <div className="term-body" data-lf-obs="runs" data-lf-obs-frame="run">
        <TerminalLines text={remoteRunFrames.map((frame) => frame.frame?.tail ?? frame.frame?.text ?? "").filter((text) => text !== "").join("\n") || "等待运行输出"} />
      </div>
    </>
  ) : (
    <ObsPlaceholder title={C.observe} note="远程 Runs 以只读观察显示；当前没有运行画面。暂停、接管与结束只在目标机器本机页面操作。" />
  );

  const filesWin = focusedWindow === "files" ? (
    <div className="win files-win focus-win" data-lf-window="files" role="region" aria-label={C.filesWindow}>
      <div className="winbar">
        <Lights />
        <div className="win-title">Files <span className="dim">— {props.remote ? "远程只读" : "本机文件"}</span></div>
        <div className="wtools"><span className="wpill">Files</span></div>
      </div>
      <div className="lf-win-body" data-lf-embedded="files">
        {props.remote
          ? <ObsPlaceholder title="Files" note="远程机器不提供 Files 只读观察；只读观察覆盖 Terminal、Browser 与 Runs。" />
          : (props.embeddedFiles ?? <ObsPlaceholder title="Files" note="正在读取本机文件…" />)}
      </div>
    </div>
  ) : null;
  const runsWin = focusedWindow === "runs" ? (
    <div className="win runs-win focus-win" data-lf-window="runs" role="region" aria-label={C.runsWindow}>
      <div className="winbar">
        <Lights />
        <div className="win-title">{C.runsWindow} <span className="dim">— {props.remote ? "远程只读观察" : "本机运行"}</span></div>
        <div className="wtools"><span className="wpill">{C.runsWindow}</span></div>
      </div>
      <div className="lf-win-body" data-lf-embedded="runs">
        {props.remote
          ? remoteRunsBody
          : (props.embeddedRuns ?? <ObsPlaceholder title={C.runsWindow} note="正在读取运行记录…" />)}
      </div>
    </div>
  ) : null;
  const screenWin = focusedWindow === "screen" ? (
    <div className="win screen-win focus-win" data-lf-window="screen" role="region" aria-label={C.screenWindow}>
      <div className="winbar">
        <Lights />
        <div className="win-title">{C.screenWindow} <span className="dim">— {props.remote ? "远程只读" : "本机屏幕"}</span></div>
        <div className="wtools"><span className="wpill">{C.screenWindow}</span></div>
      </div>
      <div className="lf-win-body" data-lf-embedded="screen">
        {props.remote
          ? <ObsPlaceholder title={C.screenWindow} note="远程机器不提供 Screen 只读观察；只读观察覆盖 Terminal、Browser 与 Runs。" />
          : (props.embeddedScreen ?? <ObsPlaceholder title={C.screenWindow} note="正在读取本机屏幕…" />)}
      </div>
    </div>
  ) : null;

  const dockPending = pendingApprovals.filter((approval) => approval.state === "pending" && approval.tool.startsWith("terminal.")).length;
  const terminalSessions = observeSessions(observation.ready, "terminal").length;
  const dockBadge = dockPending > 0 ? dockPending : terminalSessions > 0 ? terminalSessions : 0;

  const missionCard = (() => {
    if (!props.missionOpen) return null;
    const mSlot = browserSlot;
    const mPeer = terminalSlot;
    return (
      <div className="mc-overlay" data-lf-mission="true" role="region" aria-label={C.windowOverview}>
        <div className="mc-head">
          <div className="mc-title">
            {C.windowOverview}
            <kbd>Esc</kbd>
          </div>
          <div className="mc-sub">
            AI 当前操作：{task !== null ? tabLabel(focusedWindow) : "本机"} · {missionStepText}
          </div>
        </div>
        <button type="button" className="mc-close" data-lf-mission-close="true" aria-label="关闭窗口总览" onClick={props.onCloseMission}>×</button>
        <div className="mc-grid">
          <button
            type="button"
            className="mccard mc-browser mc-card sel"
            data-lf-mission-card="browser"
            onClick={() => { props.onFocusWindow("browser"); props.onCloseMission(); }}
          >
            <div className="mc-label">
              <span className="l">浏览器会话 <span className="dim">{C.windowTabs.browser} · {browserTitle || "等待画面"}</span></span>
              <span className="ai-dot"><i />{handedOver ? C.youTookOver : C.aiActive}</span>
            </div>
            <div className="mini-page">
              {mSlot !== null && mSlot.frame !== null && mSlot.frame.frame !== null && mSlot.frame.frame.format === "image" && mSlot.frame.frame.data !== undefined ? (
                <img src={`data:${mSlot.frame.frame.mime ?? "image/png"};base64,${mSlot.frame.frame.data}`} alt="" draggable={false} />
              ) : (
                <div className="mc-mini-empty">{mSlot?.placeholder?.title ?? C.noFrame}</div>
              )}
            </div>
          </button>
          <div className="mc-col">
            <button
              type="button"
              className="mccard mc-card"
              data-lf-mission-card="terminal"
              onClick={() => { props.onFocusWindow("terminal"); props.onCloseMission(); }}
            >
              <div className="mc-label">
                <span className="l">{C.terminalSession(terminalOrdinal)} <span className="dim">{C.windowTabs.terminal}{terminalCommand !== null ? ` · ${terminalCommand}` : ""}</span></span>
                <span className="ai-dot"><i />{handedOver ? C.youTookOver : paused ? C.aiPaused : C.aiActive}</span>
              </div>
              {mPeer !== null && mPeer.frame !== null && mPeer.frame.frame !== null && mPeer.frame.frame.format !== "image" ? (
                <div className="mc-term-body">
                  {(() => {
                    const raw = (mPeer.frame.frame.text ?? mPeer.frame.frame.tail ?? "").replace(/\r/g, "").split("\n").filter((line, idx, arr) => !(line === "" && idx === arr.length - 1));
                    const lines = raw.slice(-11);
                    return lines.map((line, index) => (
                      <div className={`tline${line.length > 50 ? " wrap" : ""}`} key={index}>
                        {dTerminalSegments(line).map((segment, segIndex) => (
                          <span key={segIndex} className={segment.cls}>{segment.text}</span>
                        ))}
                      </div>
                    ));
                  })()}
                </div>
              ) : terminalInteractive ? (
                <div className="mc-mini-empty">{C.youTookOver}</div>
              ) : (
                <div className="mc-mini-empty">{mPeer?.placeholder?.title ?? C.waitingFrame}</div>
              )}
            </button>
            <button
              type="button"
              className="mccard mc-card"
              data-lf-mission-card="files"
              onClick={() => { props.onFocusWindow("files"); props.onCloseMission(); }}
            >
              <div className="mc-label">
                <span className="l">{C.filesWindow} <span className="dim">本机文件 · 只读</span></span>
                <span className="ai-dot"><i />{C.observe}</span>
              </div>
              <div className="mc-files">
                {(() => {
                  const fileCalls = view?.cards.filter((call) => call.window === "files") ?? [];
                  if (fileCalls.length === 0) {
                    return <div className="row"><span className="dim">本会话还没有文件调用</span><span className="dim">只读</span></div>;
                  }
                  return fileCalls.slice(-6).map((call) => (
                    <div className="row" key={call.trace}>
                      <span>{dCallMeta(call)}</span>
                      <span className="dim">{call.tool.split(".").slice(1).join(".") || call.tool}</span>
                    </div>
                  ));
                })()}
              </div>
            </button>
          </div>
          <div className="mc-note">
            <span className="pill"><i aria-hidden="true" />窗口内容来自真实观察流，不是静态截图{browserSlot?.frame !== null && browserSlot?.frame !== undefined ? " · 更新于 " + dClockSeconds(browserSlot.frame.atMs) : ""}</span>
          </div>
        </div>
      </div>
    );
  })();

  return (
    <main className="stagewrap" data-lf-stage="true">
      <div className="stagebar">
        <div className="sb-left">
          <span className="sb-title">{C.operationDisplay}</span>
          <span className="sb-sub" data-lf-stage-sub="true">{subLabel}</span>
        </div>
        <div className="win-tabs" role="tablist" aria-label={C.windowTabsLabel}>
          {order
            .filter((window) => props.windowTabs.includes(window))
            .map((window) => (
              <button
                key={window}
                type="button"
                role="tab"
                aria-selected={focusedWindow === window}
                className={"wtab" + (focusedWindow === window ? " on" : "")}
                data-lf-window-tab={window}
                data-lf-window-tab-active={focusedWindow === window ? "true" : "false"}
                onClick={() => props.onFocusWindow(window)}
              >
                {window === "browser" ? <IconBrowser /> : window === "terminal" ? <IconTerminal /> : window === "files" ? <IconFolder /> : <IconGrid />}
                {tabLabel(window)}
                <i className="dot" aria-hidden="true" />
              </button>
            ))}
        </div>
        <div className="sb-right">
          <button
            type="button"
            className="follow"
            role="switch"
            aria-checked={props.follow}
            aria-label={C.followAi}
            data-lf-follow="true"
            data-lf-follow-on={props.follow ? "true" : "false"}
            onClick={props.onToggleFollow}
          >
            <i className="switch" aria-hidden="true" />
            {C.followAi}
          </button>
          <button type="button" className="iconbtn" data-lf-mission-open="true" aria-label={C.windowOverview} title={C.windowOverview} onClick={props.onOpenMission}>
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" width="15" height="15" aria-hidden="true">
              <path d="M9 4H5a1 1 0 0 0-1 1v4M15 4h4a1 1 0 0 1 1 1v4M9 20H5a1 1 0 0 1-1-1v-4M15 20h4a1 1 0 0 0 1-1v-4" strokeLinecap="round" />
            </svg>
          </button>
        </div>
      </div>

      <div className={"stage" + (props.missionOpen ? " mission-open" : "")} data-lf-stage-surface="true">
        <div className="menubar" aria-hidden="true">
          <div className="mbar-l">
            <span className="m-logo"><img className="smark" src={logoUrl} alt="" width={17} height={17} /></span>
            <b>Browser</b>
            <span className="mlink">File</span>
            <span className="mlink">Edit</span>
            <span className="mlink">View</span>
            <span className="mlink">History</span>
            <span className="mlink">Bookmarks</span>
          </div>
          <div className="mbar-r">
            <span className="aipill">
              <i />
              {task === null ? (props.remote ? "只读观察" : "本机会话") : handedOver ? C.youTookOver : task.state !== "running" ? C.taskState[task.state] : props.remote ? C.observe : paused ? C.aiPaused : C.aiControl}
            </span>
            <span className="kbdhint">⌘1–3 切换窗口</span>
            <span className="mbar-ico">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true"><path d="M4 9a12 12 0 0 1 16 0M7 12.5a8 8 0 0 1 10 0M10 16a4 4 0 0 1 4 0" strokeLinecap="round" /><circle cx="12" cy="19" r="1" fill="currentColor" /></svg>
            </span>
            <span className="mbar-ico">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true"><rect x="2.5" y="7" width="17" height="10" rx="2.2" /><path d="M21 10.5v3" strokeLinecap="round" /><rect x="5" y="9.5" width="10" height="5" rx="1" fill="currentColor" stroke="none" /></svg>
            </span>
            <span className="mtime">{dClockMinutes(frameNow)}</span>
          </div>
        </div>

        <button type="button" className="switch-hint" data-lf-mission-hint="true" onClick={props.onOpenMission}>
          <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true"><path d="M4 7h16M4 12h16M4 17h16" strokeLinecap="round" /></svg>
          {C.windowOverview} <kbd>⌘Tab</kbd>
        </button>

        <div
          className={"win browser-win" + (focusedWindow === "browser" ? " focus-win" : "")}
          data-lf-window="browser"
          role="group"
          aria-label={browserLabel ?? C.browserSession}
          data-lf-readonly={browserInteractive ? "false" : "true"}
        >
          <div className="winbar">
            <Lights />
            <div className="win-title">
              {C.browserSession} {browserTitle !== "" && <span className="dim">— {browserTitle}</span>}
            </div>
            <div className="wtools">{browserPill !== null && <span className={`wpill ${browserPill.cls}`} data-lf-win-pill="browser">{browserPill.text}</span>}</div>
          </div>
          <div className="bbar">
            <span className="bn" aria-hidden="true">←</span>
            <span className="bn dim" aria-hidden="true">→</span>
            <span className="bn" aria-hidden="true">⟳</span>
            <div className="urlbar">
              <IconLock />
              {address.host !== "" ? (
                <>
                  <span className="u">{address.host}</span>
                  <span className="upath">{address.path}</span>
                </>
              ) : (
                <span className="u">{task === null ? "本机" : "等待观察画面"}</span>
              )}
              <span className="uai">AI</span>
            </div>
            <div className="bavatar" aria-hidden="true" />
          </div>
          {browserPage}
        </div>

        <div
          className={"win terminal-win" + (focusedWindow === "terminal" || focusedWindow === "screen" || focusedWindow === "runs" ? " focus-win" : "") + (terminalApproval !== null && task !== null && !handedOver ? " has-approve" : "")}
          data-lf-window="terminal"
          role="group"
          aria-label={terminalLabel}
          data-lf-readonly={terminalReadOnly ? "true" : "false"}
        >
          <div className="winbar">
            <Lights />
            <div className="win-title">
              {C.terminalSession(terminalOrdinal)} {terminalCommand !== null && <span className="dim">— {terminalCommand}</span>}
              {task === null && <span className="dim">— 本机</span>}
            </div>
            <div className="wtools">{terminalPill !== null && <span className={`wpill ${terminalPill.cls}`} data-lf-win-pill="terminal">{terminalPill.text}</span>}</div>
          </div>
          {terminalBody}
          {terminalApproval !== null && task !== null && !handedOver && (
            <div className="term-approve" data-lf-term-approve="true">
              <b>{C.pendingTag}</b> · {C.approvalWaitingHint}
            </div>
          )}
        </div>

        {filesWin}
        {runsWin}
        {screenWin}
        {missionCard}

        <div className="dock" data-lf-dock="true" data-lf-dock-active={focusedWindow} role="toolbar" aria-label={C.dockLabel}>
          <button
            type="button"
            className={"dicon browser" + (focusedWindow === "browser" ? " active" : "")}
            data-lf-dock-btn="browser"
            aria-label={C.dockBrowser}
            aria-pressed={focusedWindow === "browser"}
            onClick={() => props.onFocusWindow("browser")}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" aria-hidden="true"><circle cx="12" cy="12" r="8.6" /><path d="M3.5 12h17M12 3.4c2.5 2.5 3.9 5.4 3.9 8.6s-1.4 6.1-3.9 8.6c-2.5-2.5-3.9-5.4-3.9-8.6S9.5 5.9 12 3.4z" /></svg>
            <span className="dot" aria-hidden="true" />
            <span className="tip">{C.dockBrowser}</span>
          </button>
          <button
            type="button"
            className={"dicon terminal" + (focusedWindow === "terminal" ? " active" : "")}
            data-lf-dock-btn="terminal"
            aria-label={C.dockTerminal}
            aria-pressed={focusedWindow === "terminal"}
            onClick={() => props.onFocusWindow("terminal")}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="3" stroke="none" /><path d="M7 9l3 3-3 3M12.5 15H17" strokeLinecap="round" strokeLinejoin="round" /></svg>
            {dockBadge > 0 && <span className="num" data-lf-dock-badge="true">{dockBadge}</span>}
            <span className="tip">{C.dockTerminal}</span>
          </button>
          <button
            type="button"
            className={"dicon files" + (focusedWindow === "files" ? " active" : "")}
            data-lf-dock-btn="files"
            aria-label={C.dockFiles}
            aria-pressed={focusedWindow === "files"}
            onClick={() => props.onFocusWindow("files")}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" aria-hidden="true"><path d="M3.5 7.5A2.5 2.5 0 0 1 6 5h3.6l2 2.4H18a2.5 2.5 0 0 1 2.5 2.5v6.6A2.5 2.5 0 0 1 18 19H6a2.5 2.5 0 0 1-2.5-2.5V7.5z" strokeLinejoin="round" /></svg>
            <span className="tip">{C.dockFiles}</span>
          </button>
          <button
            type="button"
            className={"dicon preview" + (focusedWindow === "screen" ? " active" : "")}
            data-lf-dock-btn="screen"
            aria-label={C.dockScreen}
            aria-pressed={focusedWindow === "screen"}
            onClick={() => props.onFocusWindow("screen")}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" aria-hidden="true"><rect x="3.5" y="5" width="17" height="14" rx="2.4" /><circle cx="9" cy="10" r="1.6" fill="currentColor" stroke="none" /><path d="M5 17l4.5-4 3.2 2.8L16 12l3 3.2" strokeLinecap="round" strokeLinejoin="round" /></svg>
            <span className="tip">{C.dockScreen}</span>
          </button>
          <span className="dsep" aria-hidden="true" />
          <button
            type="button"
            className={"dicon mission" + (props.missionOpen ? " active" : "")}
            data-lf-dock-btn="mission"
            aria-label={C.dockMission}
            aria-pressed={props.missionOpen}
            onClick={props.onOpenMission}
          >
            <IconMission />
            <span className="tip">{C.dockMission}</span>
          </button>
        </div>

        <div className="stage-caption" data-lf-stage-caption="true">
          <span className="dot" aria-hidden="true" />
          {task === null ? (
            <>
              <b>本机会话</b>
              <span className="sep" aria-hidden="true" />
              <span>Terminal · 等待 AI 任务</span>
            </>
          ) : (
            <>
              {view?.hasPlan === true && plan !== null ? (
                <b>{C.stepOf(plan.handled, plan.total)}</b>
              ) : (
                <b>{view !== null ? C.callsExecuted(view.executedCalls) : ""}</b>
              )}
              {activeCall !== null && (
                <>
                  <span className="sep" aria-hidden="true" />
                  <span><code>{activeCall.tool}</code> {activeCall.title}</span>
                </>
              )}
              {elapsedText !== "" && (
                <>
                  <span className="sep" aria-hidden="true" />
                  <span className="cap-time">{elapsedText}</span>
                </>
              )}
            </>
          )}
        </div>
      </div>
    </main>
  );
}

/* ── End-task dialog ─────────────────────────────────────────────────────────────────────── */

function DEndDialog(props: DWorkbenchProps) {
  const [outcome, setOutcome] = useState<"completed" | "aborted">("completed");
  const [reason, setReason] = useState("");
  const inputRef = useRef<HTMLInputElement | null>(null);
  useEffect(() => {
    if (props.endDialogOpen) {
      setOutcome("completed");
      setReason("");
      inputRef.current?.focus();
    }
  }, [props.endDialogOpen]);
  if (!props.endDialogOpen) return null;
  return (
    <div className="d-dialog-backdrop" data-lf-end-dialog="true" role="presentation" onClick={(event) => { if (event.target === event.currentTarget && !props.endBusy) props.onCloseEnd(); }}>
      <div className="d-dialog" role="dialog" aria-modal="true" aria-labelledby="d-end-title">
        <div className="d-dialog-head">
          <h2 id="d-end-title">{C.endDialogTitle}</h2>
          <p>{C.endDialogNote}</p>
        </div>
        <div className="d-dialog-body">
          <div className="d-dialog-choice" role="group" aria-label="结束方式">
            <button type="button" className={outcome === "completed" ? "on" : ""} data-lf-end-outcome="completed" aria-pressed={outcome === "completed"} onClick={() => setOutcome("completed")}>
              <b>{C.markCompleted}</b>
              <span>任务按已完成收尾，记录保留</span>
            </button>
            <button type="button" className={outcome === "aborted" ? "on" : ""} data-lf-end-outcome="aborted" aria-pressed={outcome === "aborted"} onClick={() => setOutcome("aborted")}>
              <b>{C.abort}</b>
              <span>停止后续调用并标记中止</span>
            </button>
          </div>
          <div>
            <label htmlFor="d-end-reason">{C.reasonOptional}</label>
            <input
              id="d-end-reason"
              ref={inputRef}
              type="text"
              maxLength={200}
              data-lf-end-reason="true"
              placeholder={C.endReasonPlaceholder}
              value={reason}
              onChange={(event) => setReason(event.target.value)}
              disabled={props.endBusy}
            />
          </div>
        </div>
        {props.endError !== null && <div className="d-dialog-error" role="alert" data-lf-end-error="true">{props.endError}</div>}
        <div className="d-dialog-foot">
          <button type="button" data-lf-end-cancel="true" disabled={props.endBusy} onClick={props.onCloseEnd}>{C.cancel}</button>
          <button
            type="button"
            className={outcome === "aborted" ? "abort" : "danger"}
            data-lf-end-confirm="true"
            disabled={props.endBusy}
            onClick={() => props.onConfirmEnd(outcome, reason)}
          >
            {props.endBusy ? C.endPending : C.endTask}
          </button>
        </div>
      </div>
    </div>
  );
}

/* ── Workbench composition ───────────────────────────────────────────────────────────────── */

export function DWorkbench(props: DWorkbenchProps) {
  return (
    <>
      <DTopbar {...props} />
      <div className={"body" + (props.opsOpen ? "" : " ops-collapsed")} data-lf-body="true">
        <DRail {...props} />
        <DOps {...props} />
        <DStage {...props} />
      </div>
      <DEndDialog {...props} />
    </>
  );
}
