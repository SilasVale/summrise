/**
 * Option D workbench (design/d-monochrome board-1 default; board-2 Mission Control).
 *
 * The app frame keeps the D chrome: 52px topbar, a 68px labelled rail (56/48 icon-only on narrow
 * screens), the 320px AI-ops sidebar and the silver-glass stage. Four rail destinations are real
 * inline pages: AI 工作台, 本机 (工具/机器), 群组 (总览/机器/活动, when joined) and 接入与策略; the
 * workbench is the AI-ops column + stage. Overlays are reserved for transient actions (本机工具
 * drawer, Mission Control, approvals, menus, group management). The stage is a real simulated desktop, not a pasted mockup: windows exist
 * only for what the task actually referenced (plus explicit local tools opened from the Dock),
 * and each can be freely dragged, focused, minimized, maximized, closed and reopened. Mission
 * Control shows those same real windows. Everything is driven by the task/event state passed
 * from `LocalApp`; the only fixture is the backend that feeds it. Observation windows are
 * read-only until takeover; after takeover (`handed_over`) the same windows host the interactive
 * operator views. With no AI task the ops sidebar says so honestly and the desktop shows an idle
 * card; no fake Browser/Terminal windows or session-manager copy is rendered before a task uses
 * them. UI copy is bilingual: English by default and Chinese via the topbar 中/EN switch.
 */
import { useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import logoUrl from "../logo.svg";
import { AI_COPY_ZH, useAiCopy } from "./localAiCopy";
import { dTileWindows, type DesktopBox } from "./localDesktopLayout";
import {
  aiApprovalView,
  aiCallTitle,
  aiCurrentCallView,
  aiElapsedClock,
  aiElapsedMs,
  aiLocalToolOf,
  aiTaskSessionQuota,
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
import type { RunRecord } from "../runFormat";
import { TaskRunWindow } from "./localTaskRun";
import {
  observePrimaryBrowser,
  observePrimaryTerminal,
  observeSessions,
  type ObserveState
} from "./observeState";
import { defaultTaskRun, taskRunEntries } from "./taskRuns";
import { useLocale } from "./locale";

/** Current copy table, refreshed by the top-level workbench on every locale render. */
let C: typeof AI_COPY_ZH = AI_COPY_ZH;

export type DMachineOption = { key: string; name: string; online: boolean; remote: boolean };
export type DLocalTool = "terminal" | "screen" | "files" | "runs";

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
  onOpenFleet: (page: "overview" | "machines" | "activity") => void;
  onRefresh: () => void;
  onReloadTasks: () => void;
  /** Navigation redesign: the active rail destination and direct page navigation. */
  navActive?: "workbench" | "machine" | "group" | "access";
  onNavWorkbench?: () => void;
  onNavMachine?: () => void;
  onNavGroup?: () => void;
  onNavAccess?: () => void;
  /** When present, DWorkbench renders this inline page beside the rail instead of ops + stage. */
  pageContent?: ReactNode;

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
  onOpenLocalTool: (tab: DLocalTool, options?: { runId?: string | null }) => void;
  onOpenTaskRun: () => void;
  openWindowRequest: { window: AiWindowKind; nonce: number } | null;
  loadRunRecord: ((runId: string) => Promise<RunRecord>) | null;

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
  if (call.state === "running" || call.state === "waiting" || call.state === "pending") return C.callState[call.state];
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

function IconMonitor() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
      <rect x="3" y="4" width="18" height="13" rx="2.2" />
      <path d="M8 21h8M12 17v4" strokeLinecap="round" />
    </svg>
  );
}
function IconCpu() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
      <rect x="6" y="6" width="12" height="12" rx="2" />
      <path d="M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4" strokeLinecap="round" />
    </svg>
  );
}
function IconUsers() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
      <path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" strokeLinecap="round" />
      <circle cx="9" cy="7" r="4" />
      <path d="M22 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75" strokeLinecap="round" />
    </svg>
  );
}
function IconShield() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
      <path d="M12 3l7 3v5c0 4.5-3 8.2-7 10-4-1.8-7-5.5-7-10V6z" strokeLinejoin="round" />
      <path d="M9 12l2 2 4-4" strokeLinecap="round" strokeLinejoin="round" />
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
  const [locale, setLocale] = useLocale();
  const { task, liveStatus, operatorPaused, pausedForTask, nowMs } = props;
  const [accountOpen, setAccountOpen] = useState(false);
  const [taskMenuOpen, setTaskMenuOpen] = useState(false);
  const taskMenuRef = useRef<HTMLDivElement | null>(null);
  const accountMenuRef = useRef<HTMLDivElement | null>(null);
  const taskTriggerRef = useRef<HTMLButtonElement | null>(null);
  const accountTriggerRef = useRef<HTMLButtonElement | null>(null);
  const taskChoices: AiTask[] = [];
  if (task !== null) taskChoices.push(task);
  for (const entry of props.recentTasks) {
    if (!taskChoices.some((known) => known.id === entry.id)) taskChoices.push(entry);
  }
  useEffect(() => {
    setTaskMenuOpen(false);
  }, [task?.id]);
  // A menu button opens onto its first item; Escape closes the menu before it can reach the
  // window-level shortcut (which would pause a running task), and focus goes back to the trigger.
  useEffect(() => {
    if (taskMenuOpen) taskMenuRef.current?.querySelector<HTMLButtonElement>('[role^="menuitem"]')?.focus();
  }, [taskMenuOpen]);
  useEffect(() => {
    if (accountOpen) accountMenuRef.current?.querySelector<HTMLButtonElement>('[role^="menuitem"]')?.focus();
  }, [accountOpen]);
  const closeMenus = (restoreFocus: boolean) => {
    const onTask = taskMenuOpen;
    const onAccount = accountOpen;
    setTaskMenuOpen(false);
    setAccountOpen(false);
    if (!restoreFocus) return;
    window.setTimeout(() => {
      if (onTask) taskTriggerRef.current?.focus();
      else if (onAccount) accountTriggerRef.current?.focus();
    }, 0);
  };
  const onMenuKeyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (!taskMenuOpen && !accountOpen) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closeMenus(true);
      return;
    }
    if (event.key === "Tab") {
      // Tabbing out of a menu dismisses it and lets focus continue naturally.
      setTaskMenuOpen(false);
      setAccountOpen(false);
      return;
    }
    const menu = taskMenuOpen ? taskMenuRef.current : accountMenuRef.current;
    if (menu === null) return;
    const items = Array.from(menu.querySelectorAll<HTMLButtonElement>('[role^="menuitem"]')).filter((item) => !item.disabled);
    if (items.length === 0) return;
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    event.preventDefault();
    const active = document.activeElement instanceof HTMLButtonElement ? items.indexOf(document.activeElement) : -1;
    let next = 0;
    if (event.key === "ArrowDown") next = active < 0 ? 0 : (active + 1) % items.length;
    else if (event.key === "ArrowUp") next = active < 0 ? items.length - 1 : (active - 1 + items.length) % items.length;
    else if (event.key === "End") next = items.length - 1;
    items[next]?.focus();
  };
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
      <header className={"topbar" + (taskMenuOpen || accountOpen ? " menu-open" : "")} data-lf-topbar="true" data-lf-group-state={props.groupState} onKeyDown={onMenuKeyDown}>
        <div className="tl">
          <button
            type="button"
            className="d-brand"
            data-lf-brand="true"
            aria-label="Summrise"
            title="Summrise"
            onClick={props.onNavWorkbench ?? props.onRailHome}
          >
            <span className="tmark smarktile">
              <img className="smark" src={logoUrl} alt="" width={26} height={26} />
            </span>
            <span className="ds">Summrise</span>
          </button>
          <span className="vsep" aria-hidden="true" />
          <nav className="crumb" data-lf-breadcrumb="true" aria-label={C.currentPositionLabel}>
            <svg className="csvg" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
              <path d="M4 6h16M4 12h10M4 18h13" strokeLinecap="round" />
            </svg>
            <span>{C.localLabel}</span>
            <span className="slash" aria-hidden="true">/</span>
            {(() => {
              const current = props.machineOptions.find((option) => option.key === props.machineKey);
              const label = current === undefined ? (props.machineOptions[0]?.name ?? C.localLabel) : `${current.name}${current.remote ? C.groupSuffix : ""}`;
              return (
                <span className="crumb-machine" data-lf-machine-wrap="true">
                  <span className="crumb-machine-text" data-lf-machine-text="true" aria-hidden="true">{label}</span>
                  <select
                    className="crumb-select"
                    data-lf-machine-selector="true"
                    aria-label={C.selectMachine}
                    title={C.machineSwitchTitle(label)}
                    value={props.machineKey}
                    onChange={(event) => props.onSelectMachine(event.target.value)}
                  >
                    {props.machineOptions.map((option) => (
                      <option key={option.key} value={option.key}>
                        {option.name}
                        {option.remote ? C.groupSuffix : ""}
                      </option>
                    ))}
                  </select>
                </span>
              );
            })()}
            {task !== null ? (
              <>
                <span className="cd" aria-hidden="true" />
                <span>{C.task}</span>
                <span className="slash" aria-hidden="true">/</span>
                <button
                  ref={taskTriggerRef}
                  type="button"
                  className="crumb-task"
                  data-lf-task-chip="true"
                  data-lf-task-picker="true"
                  aria-haspopup="menu"
                  aria-expanded={taskMenuOpen}
                  title={`${C.task} / ${task.title || C.untitledTask} · ${C.switchTaskLabel}`}
                  onClick={() => {
                    setAccountOpen(false);
                    setTaskMenuOpen((open) => !open);
                  }}
                >
                  {task.title || C.untitledTask}
                </button>
              </>
            ) : props.remote ? (
              <>
                <span className="cd" aria-hidden="true" />
                <b>{C.observe}</b>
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
          <div className="langswitch" role="group" aria-label={C.languageLabel} data-lf-locale-switch="true">
            <button
              type="button"
              className={locale === "en" ? "on" : ""}
              aria-pressed={locale === "en"}
              data-lf-locale="en"
              onClick={() => setLocale("en")}
            >
              EN
            </button>
            <button
              type="button"
              className={locale === "zh" ? "on" : ""}
              aria-pressed={locale === "zh"}
              data-lf-locale="zh"
              onClick={() => setLocale("zh")}
            >
              中文
            </button>
          </div>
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
            ref={accountTriggerRef}
            type="button"
            className="avatar"
            data-lf-avatar="true"
            aria-label={C.accountMenuLabel}
            aria-haspopup="menu"
            aria-expanded={accountOpen}
            onClick={() => {
              setTaskMenuOpen(false);
              setAccountOpen((open) => !open);
            }}
          >
            S
          </button>
        </div>
        {(taskMenuOpen || accountOpen) && (
          <div
            className="d-pop-backdrop"
            onClick={() => {
              closeMenus(false);
            }}
          />
        )}
        {taskMenuOpen && (
          <div ref={taskMenuRef} className="d-pop task-menu" role="menu" aria-label={C.switchTaskLabel} data-lf-task-menu="true">
            <h4>{C.aiTasks}</h4>
            {taskChoices.length === 0 && <div className="d-menu-note">{C.noTasksYet}</div>}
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
        )}
        {accountOpen && (
          <div ref={accountMenuRef} className="d-pop right" role="menu" aria-label={C.accountMenuLabel} data-lf-account-menu="true">
            <h4>{C.localAndGroup}</h4>
            <button type="button" role="menuitem" data-lf-open-access="true" onClick={() => { setAccountOpen(false); (props.onNavAccess ?? props.onOpenMCP)(); }}>
              <span>{C.aiAccessAndTokens}</span>
              <span className="sub">MCP</span>
            </button>
            <button type="button" role="menuitem" onClick={() => { setAccountOpen(false); props.onOpenGroupPanel(); }}>
              <span>{C.groupPanel}</span>
              <span className="sub">{props.hasGroup ? C.membersInvites : C.joinOrCreate}</span>
            </button>
            {props.hasGroup && (
              <button type="button" role="menuitem" data-lf-open-fleet="true" onClick={() => { setAccountOpen(false); (props.onNavGroup ?? (() => props.onOpenFleet("overview")))(); }}>
                <span>{C.fleetOverview}</span>
                <span className="sub">{C.readOnlyShort}</span>
              </button>
            )}
            <hr />
            <button type="button" role="menuitem" onClick={() => { setAccountOpen(false); props.onRefresh(); }}>
              <span>{C.reloadGroupState}</span>
            </button>
            <button type="button" role="menuitem" onClick={() => { setAccountOpen(false); props.onReloadTasks(); }}>
              <span>{C.reloadAiTasks}</span>
            </button>
          </div>
        )}
      </header>
    </>
  );
}

/* ── Rail + More menu ────────────────────────────────────────────────────────────────────── */

function DRail(props: DWorkbenchProps) {
  const [locale] = useLocale();
  const active = props.navActive ?? "workbench";
  const goWorkbench = props.onNavWorkbench ?? props.onRailHome;
  const goMachine = props.onNavMachine ?? props.onOpenTools;
  const goGroup = props.onNavGroup ?? props.onOpenGroup;
  const goAccess = props.onNavAccess ?? props.onOpenMCP;
  // English rail labels are short on purpose: the labelled rail is 68px (52px button), so the
  // full page names ("AI workbench", "Access & policy") live in the topbar/page h1 instead.
  const labels =
    locale === "en"
      ? { workbench: "Workbench", machine: "Machine", group: "Group", access: "Access" }
      : { workbench: C.aiWorkbench, machine: C.localLabel, group: C.groupNav, access: C.accessAndPolicy };
  const item = (
    key: "workbench" | "machine" | "group" | "access",
    label: string,
    icon: ReactNode,
    onClick: () => void
  ) => {
    const on = active === key;
    return (
      <button
        key={key}
        type="button"
        className={"rnav" + (on ? " on" : "")}
        data-lf-rail-btn={key}
        aria-current={on ? "page" : undefined}
        title={label}
        aria-label={label}
        onClick={onClick}
      >
        <span className="rnav-ico">{icon}</span>
        <span className="rnav-label">{label}</span>
      </button>
    );
  };
  return (
    <nav className="rail" data-lf-rail="true" aria-label={C.mainNav}>
      {item("workbench", labels.workbench, <IconMonitor />, goWorkbench)}
      <span className="rail-sep" aria-hidden="true" />
      {item("machine", labels.machine, <IconCpu />, goMachine)}
      {props.hasGroup && item("group", labels.group, <IconUsers />, goGroup)}
      <span className="rail-sep" aria-hidden="true" />
      {item("access", labels.access, <IconShield />, goAccess)}
    </nav>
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
          {view.state === "pending" || view.state === "expired" ? C.approxSeconds(Math.max(1, Math.round(view.remainingMs / 1000))) : ""}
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

/** One readable argument from a JSON summary, or "" when it carries no displayable fact. */
function jsonSummaryArg(raw: string): string {
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return "";
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) return "";
  const record = value as Record<string, unknown>;
  const str = (key: string): string => (typeof record[key] === "string" ? record[key] as string : "");
  const command = str("command");
  if (command !== "") {
    const args = Array.isArray(record.args) ? record.args.filter((entry): entry is string => typeof entry === "string") : [];
    return [command, ...args].join(" ");
  }
  for (const key of ["text", "data", "url", "path", "selector", "expression", "purpose", "name", "id"]) {
    const found = str(key);
    if (found !== "") return found;
  }
  return "";
}

/**
 * One bounded, human-readable argument for a wait line or a history row. JSON argv/summary
 * strings become the command or text; a server `command=...` summary keeps the command; a
 * session-only terminal/run summary uses the action card's "Run <command>" title when present.
 * Never echoes raw JSON.
 */
export function readableArg(argsSummary: string, title = "", fallback = ""): string {
  const raw = argsSummary.trim();
  let candidate = "";
  if (raw.startsWith("{") || raw.startsWith("[")) {
    candidate = jsonSummaryArg(raw);
  } else {
    const first = (raw.split(" · ")[0] ?? "").trim();
    if (first.startsWith("command=")) candidate = first.slice("command=".length);
    else if (!first.startsWith("session=") && !first.startsWith("cmd=")) candidate = first;
  }
  if (candidate === "") {
    const runTitle = /^(?:Run|运行)\s+(.+)$/.exec(title.trim());
    if (runTitle !== null && runTitle[1] !== undefined) candidate = runTitle[1];
  }
  const oneLine = candidate.replace(/\s+/g, " ").trim();
  if (oneLine === "") return fallback;
  const chars = Array.from(oneLine);
  return chars.length > 88 ? `${chars.slice(0, 87).join("")}…` : oneLine;
}

/** The running-call line under a step/card: one truthful wait sentence per kind of operation. */
function DWaitDetail(props: { call: AiCallView }) {
  const arg = readableArg(props.call.call.argsSummary, props.call.call.title ?? "", "");
  if (props.call.tool.startsWith("browser.")) {
    const shown = arg === "" ? props.call.tool : arg;
    return <>{C.pageEvalWaitBefore(shown)}<b>{C.pageEvalWaitStrong}</b>{C.pageEvalWaitAfter}</>;
  }
  if (props.call.tool.startsWith("terminal.")) {
    return arg === "" ? <>{C.terminalWaitGeneric}</> : <>{C.terminalWaitBefore}<b>{arg}</b>{C.terminalWaitAfter}</>;
  }
  if (props.call.tool.startsWith("runs.")) {
    return arg === "" ? <>{C.runsWaitGeneric}</> : <>{C.runsWaitBefore}<b>{arg}</b>{C.runsWaitAfter}</>;
  }
  return arg === "" ? <>{C.toolWaitGeneric}</> : <>{C.toolWaitBefore}<b>{arg}</b>{C.toolWaitAfter}</>;
}

type DLocalAction = "files" | "runs" | "screen" | "run";

/** The local-tool action a call card offers; null for browser, terminal and machine-scope calls. */
function localActionOf(wb: DWorkbenchProps, call: AiCallView): DLocalAction | null {
  if (wb.remote) return null;
  if (call.tool === "runs.exec") return "run";
  return aiLocalToolOf(call.tool);
}

function callMatchesFilter(call: AiCallView, filter: DOpsFilter): boolean {
  if (filter === "all") return true;
  if (filter === "browser") return call.tool.startsWith("browser.");
  if (filter === "terminal") return call.tool.startsWith("terminal.");
  if (filter === "files") return call.tool.startsWith("files.");
  return call.tool.startsWith("runs.");
}

function DCallAction(props: { call: AiCallView; wb: DWorkbenchProps }) {
  const { call, wb } = props;
  const action = localActionOf(wb, call);
  if (action === null) return null;
  const label =
    action === "files"
      ? C.openFilesAction
      : action === "runs"
        ? C.openRunsAction
        : action === "screen"
          ? C.openScreenAction
          : C.viewTaskRunAction;
  return (
    <div className="step-actions" data-lf-call-actions={call.trace}>
      {action !== "run" && <span className="step-local-note">{C.localCallNote}</span>}
      <button
        type="button"
        className="linkbtn step-action"
        data-lf-call-action={call.trace}
        data-lf-action={action}
        data-lf-open-local={action === "run" ? undefined : action}
        data-lf-open-task-run={action === "run" ? "true" : undefined}
        onClick={() => {
          if (action === "run") wb.onOpenTaskRun();
          else if (action === "runs") wb.onOpenLocalTool("runs");
          else wb.onOpenLocalTool(action);
        }}
      >
        {label}
      </button>
    </div>
  );
}

function DStepRow(props: {
  step: AiStepView;
  index: number;
  wb: DWorkbenchProps;
  filterActive: boolean;
  currentCall: AiCallView | null;
  currentNoWindow: boolean;
}) {
  const { step, wb } = props;
  const cls = stepClassOf(step.state);
  const waitingCall = step.calls.find((call) => call.state === "waiting") ?? null;
  const runningCall = step.calls.find((call) => call.state === "running") ?? null;
  const lastCall = step.calls.length > 0 ? step.calls[step.calls.length - 1]! : null;
  const headCall = waitingCall ?? runningCall ?? lastCall;
  const currentHere =
    props.currentNoWindow &&
    props.currentCall !== null &&
    props.currentCall.trace !== null &&
    step.calls.some((call) => call.trace === props.currentCall!.trace);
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
      className={`step ${cls}${currentHere ? " current-call" : ""}`}
      data-lf-step={step.index}
      data-lf-step-state={step.state}
      data-lf-step-wrap="true"
      data-lf-current-call={currentHere ? "true" : undefined}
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
        {headCall !== null && <DCallAction call={headCall} wb={wb} />}
        {cls === "active" && runningCall !== null && (
          <div className="step-detail" data-lf-call={runningCall.trace} data-lf-call-state={runningCall.state}>
            <DWaitDetail call={runningCall} />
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

function DCallCard(props: { call: AiCallView; wb: DWorkbenchProps; highlightCurrent: boolean }) {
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
      className={`step ${cls}${props.highlightCurrent ? " current-call" : ""}`}
      data-lf-step={call.call.planStep ?? 0}
      data-lf-step-state={call.state}
      data-lf-call={call.trace}
      data-lf-call-state={call.state}
      data-lf-current-call={props.highlightCurrent ? "true" : undefined}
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
        <DCallAction call={call} wb={wb} />
        {cls === "active" && (
          <div className="step-detail">
            <DWaitDetail call={call} />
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
  // A flat feed is an event timeline: newest first, pinned at the top while following. A plan
  // keeps its planned step order (a checklist, not a timeline) and pins to the bottom instead.
  const followTop = view !== null && !view.hasPlan;
  const stepsRef = useRef<HTMLDivElement>(null);
  const opsRef = useRef<HTMLElement>(null);
  const followingLatestRef = useRef(true);
  const lastTopsRef = useRef(new Map<HTMLElement, number>());
  const [followingLatest, setFollowingLatest] = useState(true);
  // The steps are the scroll host on a desktop; the whole sidebar is the host on the narrow
  // stacked layout (and as the short-viewport fallback). Follow whichever actually scrolls.
  const scrollHosts = () => {
    const hosts: HTMLElement[] = [];
    for (const el of [stepsRef.current, opsRef.current]) {
      if (el !== null && el.scrollHeight > el.clientHeight + 1) hosts.push(el);
    }
    return hosts;
  };
  const pinToLatest = (hosts: HTMLElement[]) => {
    for (const el of hosts) {
      el.scrollTop = followTop ? 0 : el.scrollHeight;
      lastTopsRef.current.set(el, el.scrollTop);
    }
  };
  useEffect(() => {
    setFilter("all");
  }, [task?.id]);
  // A new task or filter starts at the newest operation.
  useEffect(() => {
    followingLatestRef.current = true;
    lastTopsRef.current.clear();
    setFollowingLatest(true);
  }, [task?.id, filter]);
  // Stick to the newest card after every render while following. A new call, an approval card
  // opening or a call changing state all re-render DOps, so this also covers cards whose height
  // grows without changing the call count. The flat feed pins to the top; the planned steps
  // pin to the bottom. A manual scroll away from the pinned edge turns following off and a
  // return to that edge turns it back on. The scroll event caused by this pin (or by cards
  // growing while a burst of calls lands) can arrive after the content has grown again, when
  // the old edge is no longer the latest; only a move away from the previous position is the
  // operator scrolling away, so a stale position must not pause following.
  useEffect(() => {
    if (!followingLatestRef.current) return;
    pinToLatest(scrollHosts());
  });
  const onFollowScroll = () => {
    const hosts = scrollHosts();
    if (hosts.length === 0) return;
    const last = lastTopsRef.current;
    const movedAway = hosts.some((el) => {
      const previous = last.get(el);
      if (previous === undefined) return false;
      return followTop ? el.scrollTop > previous + 1 : el.scrollTop < previous - 1;
    });
    const atLatest = hosts.every((el) => (followTop ? el.scrollTop <= 2 : el.scrollHeight - el.scrollTop - el.clientHeight <= 24));
    let next = followingLatestRef.current;
    if (atLatest) next = true;
    else if (movedAway) next = false;
    if (next && !atLatest) pinToLatest(hosts);
    else for (const el of hosts) last.set(el, el.scrollTop);
    if (next !== followingLatestRef.current) {
      followingLatestRef.current = next;
      setFollowingLatest(next);
    }
  };
  if (task === null || view === null) {
    return (
      <aside className="ops" data-lf-ops="true" aria-label={C.ops}>
        <div className="ops-head">
          <div className="ops-title">
            {C.ops} <span className={"live-dot off"}><i />{props.tasksState === "failed" ? C.offline : C.live}</span>
          </div>
          <button type="button" className="otoggle" aria-label={props.opsOpen ? C.collapse : C.expand} title={props.opsOpen ? C.collapse : C.expand} aria-expanded={props.opsOpen} onClick={props.onToggleOps}>
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true"><path d="M4 7h16M4 12h16M4 17h10" strokeLinecap="round" /></svg>
          </button>
        </div>
        <div className="ops-empty" data-lf-ops-empty="true">
          <h3>{C.empty}</h3>
          <p data-lf-ops-remote={props.remote ? "true" : undefined}>
            {props.remote
              ? props.tasksState === "failed"
                ? C.remoteTasksFailedHint
                : props.tasksState === "connecting"
                  ? C.remoteTasksLoading
                  : C.remoteNoTasksNote
              : props.tasksState === "failed"
                ? C.feedFailed
                : props.tasksState === "connecting"
                  ? C.loading
                  : C.emptyHint}
          </p>
          {props.tasksState === "failed" && (
            <div className="ops-notice error" role="alert">
              {props.remote ? C.remoteTasksFailed : C.feedFailed}
              <button type="button" onClick={props.onReloadTasks}>{C.retry}</button>
            </div>
          )}
          {props.recentTasks.length > 0 && (
            <div className="recent" data-lf-recent-tasks="true">
              <b>{props.remote ? C.remoteTasksTitle : C.recent}</b>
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
  const quota = aiTaskSessionQuota(task);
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
  // Flat call cards read newest-first; planned steps keep plan order and list their unplanned
  // calls newest-first below them.
  const orderedCards = view.hasPlan ? filteredCards : [...filteredCards].reverse();
  const orderedUnplanned = [...view.unplanned].reverse();
  const historyRows = history.slice(0, 4);
  const currentCall = aiCurrentCallView(view);
  const currentNoWindow = currentCall !== null && currentCall.window === null;
  return (
    <aside
      className={"ops" + (props.opsOpen ? "" : " ops-closed")}
      ref={opsRef}
      onScroll={onFollowScroll}
      data-lf-ops="true"
      aria-label={C.ops}
    >
      <div className="ops-head">
        <div className="ops-title">
          {C.ops}{" "}
          <span className={"live-dot " + liveTone} data-lf-ops-live={liveTone || "live"}>
            <i />
            {liveText}
          </span>
        </div>
        <button type="button" className="otoggle" aria-label={props.opsOpen ? C.collapse : C.expand} title={props.opsOpen ? C.collapse : C.expand} aria-expanded={props.opsOpen} onClick={props.onToggleOps} data-lf-ops-toggle="true">
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true"><path d="M4 7h16M4 12h16M4 17h10" strokeLinecap="round" /></svg>
        </button>
      </div>
      <div className="ops-sub" data-lf-ops-sub="true">
        {C.taskTitle(task.title || C.untitledTask)} · {view.summary}
      </div>
      {(task.state === "running" || task.state === "handed_over") && (
        <div
          className="ops-quota"
          data-lf-session-quota="true"
          data-lf-session-quota-state={quota.state}
        >
          <span className="quota-count" data-lf-session-quota-count="true">
            {C.sessionQuota(quota.used, quota.limit)}
          </span>
          {quota.state === "near" && (
            <span className="quota-note">
              {task.origin === "auto" ? C.sessionQuotaNearAuto : C.sessionQuotaNearManual}
            </span>
          )}
        </div>
      )}
      {(task.state === "running" || task.state === "handed_over") && quota.state === "full" && (
        <div className="ops-notice quota-full" role="status" data-lf-session-quota-full="true">
          <b>{task.origin === "auto" ? C.sessionQuotaFullAuto : C.sessionQuotaFullManual}</b>
          {!props.remote && (
            <button type="button" data-lf-session-quota-end="true" onClick={props.onOpenEnd}>
              {C.endTask}
            </button>
          )}
        </div>
      )}
      {task.aiDetached && task.state === "running" && !props.remote && (
        <div className="ops-notice" data-lf-detached-note="true">{C.detachedNote}</div>
      )}
      {(task.state === "completed" || task.state === "aborted" || task.state === "expired") && (
        <div className="ops-notice" data-lf-ended-note="true">{C.taskEndedNote}</div>
      )}
      <div className="chips" role="group" aria-label={C.filterLabel}>
        {(
          [
            ["all", C.filterAll, counts.all],
            ["browser", C.filterBrowser, counts.browser],
            ["terminal", C.filterTerminal, counts.terminal],
            ["files", C.filterFiles, counts.files],
            ["runs", C.filterRuns, counts.runs]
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

      <div
        className="steps"
        ref={stepsRef}
        onScroll={onFollowScroll}
        data-lf-ops-following={followingLatest ? "true" : "false"}
      >
        {view.hasPlan ? (
          filteredSteps.length === 0 ? (
            <div className="ops-notice" data-lf-ops-filter-empty="true">{C.filterEmpty}</div>
          ) : (
            filteredSteps.map((step) => (
              <DStepRow
                key={step.index}
                step={step}
                index={step.index}
                wb={props}
                filterActive={filter !== "all"}
                currentCall={currentCall}
                currentNoWindow={currentNoWindow}
              />
            ))
          )
        ) : filteredCards.length === 0 ? (
          <div className="ops-notice" data-lf-ops-filter-empty="true">{C.filterEmpty}</div>
        ) : (
          orderedCards.map((call) => (
            <DCallCard key={call.trace} call={call} wb={props} highlightCurrent={currentNoWindow && currentCall?.trace === call.trace} />
          ))
        )}
        {view.hasPlan &&
          view.unplanned.length > 0 &&
          (filter === "all" || view.unplanned.some((call) => callMatchesFilter(call, filter))) &&
          orderedUnplanned.map((call) => (
            <DCallCard key={`unplanned-${call.trace}`} call={call} wb={props} highlightCurrent={currentNoWindow && currentCall?.trace === call.trace} />
          ))}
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
            const title = readableArg(approval.argsSummary, "", aiCallTitle(approval.tool, approval.argsSummary));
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
        {showHandback && <div className="hint">{C.handbackHint}</div>}
        {props.remote && task.state === "running" && (
          <div className="hint" data-lf-remote-readonly-hint="true">{C.remoteReadonlyHint}</div>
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

const DESKTOP_WINDOW_ORDER: readonly AiWindowKind[] = ["browser", "terminal", "files", "runs", "screen"];

function desktopWindowOfKind(kind: string): AiWindowKind | null {
  if (kind === "browser" || kind === "terminal" || kind === "files" || kind === "screen") return kind;
  if (kind === "run" || kind === "runs") return "runs";
  return null;
}

type DFrameOffset = { x: number; y: number };
type DFrameBox = { x: number; y: number; w: number; h: number };
type DResizeEdge = "n" | "e" | "s" | "w" | "ne" | "nw" | "se" | "sw";

const D_WINDOW_MIN_W = 240;
const D_WINDOW_MIN_H = 160;
const D_RESIZE_EDGES: readonly DResizeEdge[] = ["n", "e", "s", "w", "ne", "nw", "se", "sw"];

function dClamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), Math.max(min, max));
}

/** Keep an explicit window box inside a stage of this size; the minimum yields to a smaller stage. */
function dClampBox(box: DFrameBox, stageW: number, stageH: number): DFrameBox {
  const minW = Math.min(D_WINDOW_MIN_W, stageW);
  const minH = Math.min(D_WINDOW_MIN_H, stageH);
  const w = dClamp(Math.round(box.w), minW, stageW);
  const h = dClamp(Math.round(box.h), minH, stageH);
  return {
    x: dClamp(Math.round(box.x), 0, stageW - w),
    y: dClamp(Math.round(box.y), 0, stageH - h),
    w,
    h
  };
}

function dBoxEquals(a: DFrameBox, b: DFrameBox): boolean {
  return a.x === b.x && a.y === b.y && a.w === b.w && a.h === b.h;
}

/** Stage coordinates are the stage's padding box (absolute children use it as their containing
 * block). In a real browser clientWidth/Left exclude the 1px frame; jsdom has no layout, so fall
 * back to the measured rect there. */
function dStageMetrics(stage: HTMLElement, rect: DOMRect): { left: number; top: number; width: number; height: number } {
  const measured = stage.clientWidth > 0 && stage.clientHeight > 0;
  return {
    left: rect.left + (measured ? stage.clientLeft : 0),
    top: rect.top + (measured ? stage.clientTop : 0),
    width: measured ? stage.clientWidth : Math.round(rect.width),
    height: measured ? stage.clientHeight : Math.round(rect.height)
  };
}

type DWindowFrameProps = {
  kind: AiWindowKind;
  title: ReactNode;
  ariaLabel: string;
  pill: { text: string; cls: string } | null;
  readOnly: boolean;
  active: boolean;
  maximized: boolean;
  offset: DFrameOffset;
  box: DFrameBox | null;
  /** Automatic multi-window tile placement; ignored once `box` is explicit. */
  tile: DesktopBox | null;
  zIndex: number;
  onFocus: (kind: AiWindowKind) => void;
  onClose: (kind: AiWindowKind) => void;
  onMinimize: (kind: AiWindowKind) => void;
  onToggleMaximize: (kind: AiWindowKind) => void;
  onOffset: (kind: AiWindowKind, offset: DFrameOffset) => void;
  onBox: (kind: AiWindowKind, box: DFrameBox) => void;
  children: ReactNode;
};

/**
 * One real desktop window: a title bar that moves the window with the pointer (clamped to the
 * stage), 8 edge/corner handles that resize it freely within the stage, close/minimize/maximize
 * controls, focus and z-order. Unresized windows keep their CSS placement and drag offset; the
 * first resize or a drag after it uses an explicit stage box so right/bottom-anchored defaults
 * cannot shift when their size changes. It is not a static mock: a window appears only when the
 * task or an explicitly opened local tool actually runs it.
 */
function DWindowFrame(props: DWindowFrameProps) {
  const drag = useRef<{
    pointerId: number;
    startX: number;
    startY: number;
    originX: number;
    originY: number;
    stageW: number;
    stageH: number;
    baseLeft: number;
    baseTop: number;
    width: number;
    height: number;
    box: DFrameBox | null;
  } | null>(null);
  const resize = useRef<{
    pointerId: number;
    edge: DResizeEdge;
    startX: number;
    startY: number;
    left: number;
    top: number;
    right: number;
    bottom: number;
    stageW: number;
    stageH: number;
    minW: number;
    minH: number;
  } | null>(null);
  const [dragging, setDragging] = useState(false);
  const [resizing, setResizing] = useState(false);
  const pointerIdOf = (event: ReactPointerEvent<HTMLDivElement>): number => event.pointerId ?? 0;
  const onBarPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (props.maximized || event.button !== 0) return;
    const target = event.target as HTMLElement;
    if (target.closest("button")) return;
    const win = event.currentTarget.closest(".win") as HTMLElement | null;
    const stage = event.currentTarget.closest(".stage") as HTMLElement | null;
    if (win === null || stage === null) return;
    const stageRect = stage.getBoundingClientRect();
    if (props.box !== null) {
      const metrics = dStageMetrics(stage, stageRect);
      drag.current = {
        pointerId: pointerIdOf(event),
        startX: event.clientX,
        startY: event.clientY,
        originX: 0,
        originY: 0,
        stageW: metrics.width,
        stageH: metrics.height,
        baseLeft: 0,
        baseTop: 0,
        width: props.box.w,
        height: props.box.h,
        box: props.box
      };
    } else {
      const winRect = win.getBoundingClientRect();
      drag.current = {
        pointerId: pointerIdOf(event),
        startX: event.clientX,
        startY: event.clientY,
        originX: props.offset.x,
        originY: props.offset.y,
        stageW: stageRect.width,
        stageH: stageRect.height,
        baseLeft: winRect.left - stageRect.left - props.offset.x,
        baseTop: winRect.top - stageRect.top - props.offset.y,
        width: winRect.width,
        height: winRect.height,
        box: null
      };
    }
    try {
      event.currentTarget.setPointerCapture(pointerIdOf(event));
    } catch {
      /* jsdom/older browsers may not implement pointer capture */
    }
    setDragging(true);
    event.stopPropagation();
    props.onFocus(props.kind);
    event.preventDefault();
  };
  const onBarPointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (current === null || pointerIdOf(event) !== current.pointerId) return;
    if (current.box !== null) {
      const dx = Math.round(event.clientX - current.startX);
      const dy = Math.round(event.clientY - current.startY);
      const x = current.stageW > 0 ? dClamp(current.box.x + dx, 0, current.stageW - current.box.w) : current.box.x + dx;
      const y = current.stageH > 0 ? dClamp(current.box.y + dy, 0, current.stageH - current.box.h) : current.box.y + dy;
      props.onBox(props.kind, { ...current.box, x, y });
      return;
    }
    let x = current.originX + (event.clientX - current.startX);
    let y = current.originY + (event.clientY - current.startY);
    if (current.stageW > 0 && current.width > 0) {
      const maxX = current.stageW - current.width - current.baseLeft;
      const maxY = current.stageH - current.height - current.baseTop;
      const minX = Math.min(-current.baseLeft, maxX);
      const maxBoundX = Math.max(-current.baseLeft, maxX);
      const minY = Math.min(-current.baseTop, maxY);
      const maxBoundY = Math.max(-current.baseTop, maxY);
      x = Math.min(Math.max(x, minX), maxBoundX);
      y = Math.min(Math.max(y, minY), maxBoundY);
    }
    props.onOffset(props.kind, { x: Math.round(x), y: Math.round(y) });
  };
  const endDrag = (event: ReactPointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (current === null || pointerIdOf(event) !== current.pointerId) return;
    drag.current = null;
    setDragging(false);
    try {
      event.currentTarget.releasePointerCapture(pointerIdOf(event));
    } catch {
      /* ignore */
    }
  };
  const onResizePointerDown = (event: ReactPointerEvent<HTMLDivElement>, edge: DResizeEdge) => {
    if (props.maximized || event.button !== 0) return;
    const win = event.currentTarget.closest(".win") as HTMLElement | null;
    const stage = event.currentTarget.closest(".stage") as HTMLElement | null;
    if (win === null || stage === null) return;
    const stageRect = stage.getBoundingClientRect();
    const metrics = dStageMetrics(stage, stageRect);
    const stageW = metrics.width;
    const stageH = metrics.height;
    const minW = Math.min(D_WINDOW_MIN_W, stageW);
    const minH = Math.min(D_WINDOW_MIN_H, stageH);
    let left: number;
    let top: number;
    let right: number;
    let bottom: number;
    if (props.box !== null) {
      left = props.box.x;
      top = props.box.y;
      right = props.box.x + props.box.w;
      bottom = props.box.y + props.box.h;
    } else {
      const winRect = win.getBoundingClientRect();
      left = Math.round(winRect.left - metrics.left);
      top = Math.round(winRect.top - metrics.top);
      right = left + Math.round(winRect.width);
      bottom = top + Math.round(winRect.height);
    }
    if (stageW > 0) {
      left = dClamp(left, 0, Math.max(0, stageW - minW));
      right = dClamp(right, left + minW, stageW);
    }
    if (stageH > 0) {
      top = dClamp(top, 0, Math.max(0, stageH - minH));
      bottom = dClamp(bottom, top + minH, stageH);
    }
    resize.current = {
      pointerId: pointerIdOf(event),
      edge,
      startX: event.clientX,
      startY: event.clientY,
      left,
      top,
      right,
      bottom,
      stageW,
      stageH,
      minW,
      minH
    };
    try {
      event.currentTarget.setPointerCapture(pointerIdOf(event));
    } catch {
      /* jsdom/older browsers may not implement pointer capture */
    }
    // Promote the window to an explicit stage box before moving it, so its anchored default
    // (terminal: right/bottom) cannot make the opposite edge jump as the size changes.
    props.onBox(props.kind, { x: left, y: top, w: right - left, h: bottom - top });
    setResizing(true);
    event.stopPropagation();
    props.onFocus(props.kind);
    event.preventDefault();
  };
  const onResizePointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const current = resize.current;
    if (current === null || pointerIdOf(event) !== current.pointerId) return;
    const dx = Math.round(event.clientX - current.startX);
    const dy = Math.round(event.clientY - current.startY);
    let { left, top, right, bottom } = current;
    if (current.edge.includes("w")) left = dClamp(current.left + dx, 0, current.right - current.minW);
    if (current.edge.includes("e")) right = dClamp(current.right + dx, current.left + current.minW, current.stageW);
    if (current.edge.includes("n")) top = dClamp(current.top + dy, 0, current.bottom - current.minH);
    if (current.edge.includes("s")) bottom = dClamp(current.bottom + dy, current.top + current.minH, current.stageH);
    props.onBox(props.kind, { x: left, y: top, w: right - left, h: bottom - top });
  };
  const endResize = (event: ReactPointerEvent<HTMLDivElement>) => {
    const current = resize.current;
    if (current === null || pointerIdOf(event) !== current.pointerId) return;
    resize.current = null;
    setResizing(false);
    try {
      event.currentTarget.releasePointerCapture(pointerIdOf(event));
    } catch {
      /* ignore */
    }
  };
  const boxStyle = props.box !== null
    ? {
        left: props.box.x,
        top: props.box.y,
        width: props.box.w,
        height: props.box.h,
        right: "auto",
        bottom: "auto",
        minWidth: 0,
        minHeight: 0,
        maxWidth: "none",
        maxHeight: "none",
        transform: "none"
      }
    : null;
  // A tiled window keeps CSS default drag/resize semantics (drag is an offset, resize promotes
  // to an explicit box) while its default placement and size come from the desktop tile.
  const tileStyle = props.box === null && props.tile !== null
    ? {
        left: props.tile.x,
        top: props.tile.y,
        width: props.tile.w,
        height: props.tile.h,
        right: "auto",
        bottom: "auto",
        minWidth: 0,
        minHeight: 0,
        maxWidth: "none",
        maxHeight: "none"
      }
    : null;
  return (
    <div
      className={`win ${props.kind}-win${props.active ? " focus-win is-active" : ""}${props.maximized ? " is-maxed" : ""}${dragging ? " is-dragging" : ""}${resizing ? " is-resizing" : ""}`}
      data-lf-window={props.kind}
      data-lf-win-active={props.active ? "true" : "false"}
      data-lf-win-maximized={props.maximized ? "true" : "false"}
      data-lf-win-offset={`${props.offset.x},${props.offset.y}`}
      data-lf-win-box={props.box !== null ? `${props.box.x},${props.box.y},${props.box.w},${props.box.h}` : undefined}
      data-lf-win-tile={props.box === null && props.tile !== null ? `${props.tile.x},${props.tile.y},${props.tile.w},${props.tile.h}` : undefined}
      data-lf-readonly={props.readOnly ? "true" : "false"}
      role="group"
      aria-label={props.ariaLabel}
      style={props.box !== null && boxStyle !== null
        ? { ...boxStyle, zIndex: props.zIndex }
        : tileStyle !== null
          ? { ...tileStyle, transform: `translate(${props.offset.x}px, ${props.offset.y}px)`, zIndex: props.zIndex }
          : { transform: `translate(${props.offset.x}px, ${props.offset.y}px)`, zIndex: props.zIndex }}
      onPointerDown={() => {
        if (!props.active) props.onFocus(props.kind);
      }}
    >
      <div
        className="winbar"
        data-lf-win-drag="true"
        title={C.dragWindowTitle}
        onPointerDown={onBarPointerDown}
        onPointerMove={onBarPointerMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onDoubleClick={(event) => {
          if ((event.target as HTMLElement).closest("button")) return;
          props.onToggleMaximize(props.kind);
        }}
      >
        <div className="lights" role="group" aria-label={C.windowControlsLabel}>
          <button
            type="button"
            className="wbtn close"
            data-lf-win-close="true"
            aria-label={`${C.closeWindow} ${props.ariaLabel}`}
            title={C.closeWindow}
            onClick={(event) => {
              event.stopPropagation();
              props.onClose(props.kind);
            }}
          >
            <i className="r" />
          </button>
          <button
            type="button"
            className="wbtn min"
            data-lf-win-min="true"
            aria-label={`${C.minimizeWindow} ${props.ariaLabel}`}
            title={C.minimizeWindow}
            onClick={(event) => {
              event.stopPropagation();
              props.onMinimize(props.kind);
            }}
          >
            <i className="y" />
          </button>
          <button
            type="button"
            className="wbtn max"
            data-lf-win-max="true"
            aria-label={`${props.maximized ? C.restoreWindow : C.maximizeWindow} ${props.ariaLabel}`}
            title={props.maximized ? C.restoreWindow : C.maximizeWindow}
            onClick={(event) => {
              event.stopPropagation();
              props.onToggleMaximize(props.kind);
            }}
          >
            <i className="g" />
          </button>
        </div>
        <div className="win-title">{props.title}</div>
        <div className="wtools">
          {props.pill !== null && <span className={`wpill ${props.pill.cls}`} data-lf-win-pill={props.kind}>{props.pill.text}</span>}
        </div>
      </div>
      {props.children}
      {!props.maximized && D_RESIZE_EDGES.map((edge) => (
        <div
          key={edge}
          className={`win-resize win-resize-${edge}`}
          data-lf-win-resize={edge}
          aria-hidden="true"
          onPointerDown={(event) => onResizePointerDown(event, edge)}
          onPointerMove={onResizePointerMove}
          onPointerUp={endResize}
          onPointerCancel={endResize}
        />
      ))}
    </div>
  );
}

function DDesktopIcon({ kind }: { kind: AiWindowKind }) {
  if (kind === "browser") {
    return (
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" aria-hidden="true">
        <circle cx="12" cy="12" r="8.6" />
        <path d="M3.5 12h17M12 3.4c2.5 2.5 3.9 5.4 3.9 8.6s-1.4 6.1-3.9 8.6c-2.5-2.5-3.9-5.4-3.9-8.6S9.5 5.9 12 3.4z" />
      </svg>
    );
  }
  if (kind === "terminal") {
    return (
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
        <rect x="3" y="4" width="18" height="16" rx="3" stroke="none" />
        <path d="M7 9l3 3-3 3M12.5 15H17" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    );
  }
  if (kind === "files") {
    return (
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" aria-hidden="true">
        <path d="M3.5 7.5A2.5 2.5 0 0 1 6 5h3.6l2 2.4H18a2.5 2.5 0 0 1 2.5 2.5v6.6A2.5 2.5 0 0 1 18 19H6a2.5 2.5 0 0 1-2.5-2.5V7.5z" strokeLinejoin="round" />
      </svg>
    );
  }
  if (kind === "runs") {
    return (
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" aria-hidden="true">
        <rect x="3.5" y="5" width="17" height="14" rx="3" />
        <path d="M10 8.8l5.2 3.2-5.2 3.2V8.8z" fill="currentColor" stroke="none" />
      </svg>
    );
  }
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" aria-hidden="true">
      <rect x="3.5" y="5" width="17" height="14" rx="2.4" />
      <circle cx="9" cy="10" r="1.6" fill="currentColor" stroke="none" />
      <path d="M5 17l4.5-4 3.2 2.8L16 12l3 3.2" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function DIdleCard(props: { title: string; body: string; hint?: string; action?: ReactNode }) {
  return (
    <div className="desk-idle" data-lf-desktop-idle="true" role="status">
      <div className="desk-idle-art" aria-hidden="true">
        <span className="di-pane di-pane-a" />
        <span className="di-pane di-pane-b" />
        <span className="di-pane di-pane-c" />
        <span className="di-cursor" />
      </div>
      <h3 className="desk-idle-title">{props.title}</h3>
      <p className="desk-idle-body">{props.body}</p>
      {props.action !== undefined && <div className="desk-idle-action-row">{props.action}</div>}
      {props.hint !== undefined && props.hint !== "" && <p className="desk-idle-hint">{props.hint}</p>}
    </div>
  );
}

function DStage(props: DWorkbenchProps) {
  const C = useAiCopy();
  const { task, view, observation, nowMs } = props;
  const [frameNow, setFrameNow] = useState(nowMs);
  useEffect(() => setFrameNow(nowMs), [nowMs]);

  const taskId = task?.id ?? null;
  const [offsets, setOffsets] = useState<Record<string, DFrameOffset>>({});
  const [boxes, setBoxes] = useState<Record<string, DFrameBox>>({});
  const [zOrder, setZOrder] = useState<AiWindowKind[]>([]);
  const [closedAi, setClosedAi] = useState<Set<AiWindowKind>>(() => new Set());
  const [minimizedAi, setMinimizedAi] = useState<Set<AiWindowKind>>(() => new Set());
  const [maximized, setMaximized] = useState<AiWindowKind | null>(null);
  const [openLocal, setOpenLocal] = useState<Set<AiWindowKind>>(() => new Set());
  const [minimizedLocal, setMinimizedLocal] = useState<Set<AiWindowKind>>(() => new Set());
  const [localActive, setLocalActive] = useState<AiWindowKind | null>(null);
  const [runPick, setRunPick] = useState<string | null>(null);
  const [stageSize, setStageSize] = useState<{ w: number; h: number }>({ w: 0, h: 0 });
  const lastTaskId = useRef<string | null | undefined>(undefined);
  const handledOpenRequest = useRef(0);
  const stageRef = useRef<HTMLDivElement>(null);
  const clampStageRef = useRef<(() => void) | null>(null);
  const boxesRef = useRef(boxes);
  boxesRef.current = boxes;
  const offsetsRef = useRef(offsets);
  offsetsRef.current = offsets;

  // The viewport, the ops toggle and topbar wrapping all change the stage without touching a
  // window's state. Re-clamp every explicit box and pull dragged windows back inside when that
  // happens; otherwise a box that fit a wide stage (or a window dragged to its right edge) is
  // clipped off the smaller stage and its titlebar controls become unreachable. Windows that
  // are currently hidden lose their drag offset so reopening them lands on their CSS placement.
  useEffect(() => {
    const stage = stageRef.current;
    if (stage === null) return;
    const measureStage = () => {
      const measured = dStageMetrics(stage, stage.getBoundingClientRect());
      if (measured.width < 1 || measured.height < 1) return null;
      const next = { w: Math.round(measured.width), h: Math.round(measured.height) };
      setStageSize((previous) => (previous.w === next.w && previous.h === next.h ? previous : next));
      return measured;
    };
    const keepInStage = () => {
      const metrics = measureStage();
      if (metrics === null) return;
      const stageW = Math.round(metrics.width);
      const stageH = Math.round(metrics.height);
      const currentBoxes = boxesRef.current;
      const currentOffsets = offsetsRef.current;
      const nextBoxes: Record<string, DFrameBox> = { ...currentBoxes };
      const visibleKinds = new Set<AiWindowKind>();
      let boxesChanged = false;
      for (const el of Array.from(stage.querySelectorAll<HTMLElement>("[data-lf-window]"))) {
        const kind = desktopWindowOfKind(el.getAttribute("data-lf-window") ?? "");
        if (kind === null || nextBoxes[kind] !== undefined) continue;
        visibleKinds.add(kind);
        // An untouched tiled window follows the automatic tile when the stage changes; its radio
        // is the tile layout, not the old pixel rect that just overflowed. A window the operator
        // dragged keeps the ordinary path (its offset is clamped / promoted like any other window).
        const offset = currentOffsets[kind];
        const dragged = offset !== undefined && (offset.x !== 0 || offset.y !== 0);
        if (!dragged && el.getAttribute("data-lf-win-tile") !== null) continue;
        const win = el.getBoundingClientRect();
        if (win.width <= 0 || win.height <= 0) continue;
        const x = Math.round(win.left - metrics.left);
        const y = Math.round(win.top - metrics.top);
        const w = Math.round(win.width);
        const h = Math.round(win.height);
        if (x >= -1 && y >= -1 && x + w <= stageW + 1 && y + h <= stageH + 1) continue;
        nextBoxes[kind] = dClampBox({ x, y, w, h }, stageW, stageH);
        boxesChanged = true;
      }
      for (const [key, box] of Object.entries(currentBoxes)) {
        const clamped = dClampBox(box, stageW, stageH);
        if (!dBoxEquals(box, clamped)) {
          nextBoxes[key] = clamped;
          boxesChanged = true;
        }
      }
      let nextOffsets: Record<string, DFrameOffset> | null = null;
      for (const [key, offset] of Object.entries(currentOffsets)) {
        const settled = nextBoxes[key] !== undefined || !visibleKinds.has(key as AiWindowKind);
        if (settled && (offset.x !== 0 || offset.y !== 0)) {
          nextOffsets = nextOffsets ?? { ...currentOffsets };
          nextOffsets[key] = { x: 0, y: 0 };
        }
      }
      if (boxesChanged) {
        boxesRef.current = nextBoxes;
        setBoxes(nextBoxes);
      }
      if (nextOffsets !== null) {
        offsetsRef.current = nextOffsets;
        setOffsets(nextOffsets);
      }
    };
    clampStageRef.current = keepInStage;
    measureStage();
    const observer = typeof ResizeObserver !== "undefined" ? new ResizeObserver(keepInStage) : null;
    observer?.observe(stage);
    window.addEventListener("resize", keepInStage);
    return () => {
      if (clampStageRef.current === keepInStage) clampStageRef.current = null;
      observer?.disconnect();
      window.removeEventListener("resize", keepInStage);
    };
  }, []);

  useEffect(() => {
    if (lastTaskId.current === taskId) return;
    lastTaskId.current = taskId;
    setOffsets({});
    setBoxes({});
    setZOrder([]);
    setClosedAi(new Set());
    setMinimizedAi(new Set());
    setMaximized(null);
    setOpenLocal(new Set());
    setMinimizedLocal(new Set());
    setLocalActive(null);
    setRunPick(null);
  }, [taskId]);

  const observedKinds: AiWindowKind[] = (() => {
    const found: AiWindowKind[] = [];
    const add = (kind: string) => {
      const window = desktopWindowOfKind(kind);
      if (window !== null && !found.includes(window)) found.push(window);
    };
    if (observation.ready !== null) for (const session of observation.ready.sessions) add(session.kind);
    for (const frame of Object.values(observation.frames)) add(frame.kind);
    return found;
  })();

  // Task windows only: Browser, Terminal and the task's own Run. Local Files, Runs history and
  // Screen are local tools opened from the stagebar sheet, never task windows.
  const taskWindowOrder: readonly AiWindowKind[] = ["browser", "terminal", "runs"];
  const aiWindows: AiWindowKind[] = task !== null
    ? taskWindowOrder.filter((window) => props.windowTabs.includes(window) || observedKinds.includes(window))
    : [];
  const taskRunList = task !== null ? taskRunEntries(task, observation) : [];
  const selectedTaskRun =
    taskRunList.find((entry) => entry.key === runPick) ?? defaultTaskRun(taskRunList);
  const localApps: AiWindowKind[] = props.remote
    ? []
    : (["terminal", "files", "runs", "screen"] as AiWindowKind[]).filter((window) =>
        window === "terminal"
          ? props.interactiveTerminal !== null
          : window === "files"
            ? props.embeddedFiles !== null
            : window === "runs"
              ? props.embeddedRuns !== null
              : props.embeddedScreen !== null
      );

  const openAi = aiWindows.filter((window) => !closedAi.has(window));
  const visibleAi = openAi.filter((window) => !minimizedAi.has(window));
  const openLocalWindows = localApps.filter((window) => openLocal.has(window));
  const visibleLocal = openLocalWindows.filter((window) => !minimizedLocal.has(window));
  const visible = task !== null ? visibleAi : visibleLocal;
  const visibleKey = visible.join(",");
  // Local AI tasks with a multi-window set tile the operation windows by default. Remote
  // observation keeps its existing CSS boxes; drag/resize still promote any window to an
  // explicit box and take precedence over the tile.
  const tileLayout = useMemo(
    () => (task !== null && !props.remote ? dTileWindows(visible, stageSize.w, stageSize.h) : {}),
    [task, props.remote, visibleKey, stageSize.w, stageSize.h]
  );
  const tileLayoutKey = `${visibleKey}|${stageSize.w}x${stageSize.h}`;
  const hadTileLayout = useRef(false);
  useEffect(() => {
    const hasTiles = Object.keys(tileLayout).length > 0;
    // Re-run the ordinary overflow clamp after a tile change so a window that just left the tile
    // (e.g. a narrower stage fell back to CSS) is still pulled inside the stage.
    if (hasTiles || hadTileLayout.current) clampStageRef.current?.();
    hadTileLayout.current = hasTiles;
  }, [tileLayoutKey]);
  const dockApps = task !== null ? aiWindows : localApps;
  const focused = task !== null ? props.focusedWindow : null;

  const orderedVisible = zOrder.filter((window) => visible.includes(window));
  const fallbackActive = orderedVisible.length > 0 ? orderedVisible[orderedVisible.length - 1] : visible[0] ?? null;
  const active: AiWindowKind | null = task !== null
    ? (focused !== null && visible.includes(focused) ? focused : fallbackActive)
    : (localActive !== null && visible.includes(localActive) ? localActive : fallbackActive);

  const activate = (kind: AiWindowKind) => {
    setZOrder((previous) => [...previous.filter((window) => window !== kind), kind]);
    if (task !== null) props.onFocusWindow(kind);
    else setLocalActive(kind);
  };

  const openOrFocus = (kind: AiWindowKind) => {
    setZOrder((previous) => [...previous.filter((window) => window !== kind), kind]);
    if (task !== null) {
      setClosedAi((previous) => {
        if (!previous.has(kind)) return previous;
        const next = new Set(previous);
        next.delete(kind);
        return next;
      });
      setMinimizedAi((previous) => {
        if (!previous.has(kind)) return previous;
        const next = new Set(previous);
        next.delete(kind);
        return next;
      });
      props.onFocusWindow(kind);
    } else {
      setOpenLocal((previous) => {
        if (previous.has(kind)) return previous;
        const next = new Set(previous);
        next.add(kind);
        return next;
      });
      setMinimizedLocal((previous) => {
        if (!previous.has(kind)) return previous;
        const next = new Set(previous);
        next.delete(kind);
        return next;
      });
      setLocalActive(kind);
    }
  };

  // A call-card action ("View task run") asks the stage to open/focus a task Run window even when
  // the operator had closed or minimized it; the LocalApp owns the request counter.
  useEffect(() => {
    const request = props.openWindowRequest;
    if (request === null || request.nonce === handledOpenRequest.current) return;
    handledOpenRequest.current = request.nonce;
    if (task !== null && aiWindows.includes(request.window)) openOrFocus(request.window);
  }, [props.openWindowRequest]);

  const closeWindow = (kind: AiWindowKind) => {
    setMaximized((current) => (current === kind ? null : current));
    if (task !== null) {
      setClosedAi((previous) => new Set(previous).add(kind));
      setMinimizedAi((previous) => {
        if (!previous.has(kind)) return previous;
        const next = new Set(previous);
        next.delete(kind);
        return next;
      });
    } else {
      setOpenLocal((previous) => {
        if (!previous.has(kind)) return previous;
        const next = new Set(previous);
        next.delete(kind);
        return next;
      });
      setMinimizedLocal((previous) => {
        if (!previous.has(kind)) return previous;
        const next = new Set(previous);
        next.delete(kind);
        return next;
      });
      const remaining = visibleLocal.filter((window) => window !== kind);
      setLocalActive(remaining.length > 0 ? remaining[remaining.length - 1] : null);
    }
  };

  const minimizeWindow = (kind: AiWindowKind) => {
    setMaximized((current) => (current === kind ? null : current));
    if (task !== null) {
      setMinimizedAi((previous) => new Set(previous).add(kind));
    } else {
      setMinimizedLocal((previous) => new Set(previous).add(kind));
      const remaining = visibleLocal.filter((window) => window !== kind);
      setLocalActive(remaining.length > 0 ? remaining[remaining.length - 1] : null);
    }
  };

  const toggleMaximize = (kind: AiWindowKind) => {
    if (active !== kind) activate(kind);
    setMaximized((current) => (current === kind ? null : kind));
  };

  const setWindowOffset = (kind: AiWindowKind, offset: DFrameOffset) => {
    setOffsets((previous) => ({ ...previous, [kind]: offset }));
  };
  const setWindowBox = (kind: AiWindowKind, box: DFrameBox) => {
    setBoxes((previous) => ({ ...previous, [kind]: box }));
    setOffsets((previous) => (previous[kind]?.x === 0 && previous[kind]?.y === 0 ? previous : { ...previous, [kind]: { x: 0, y: 0 } }));
  };
  const zIndexFor = (kind: AiWindowKind): number => {
    if (active === kind) return 30;
    const rank = orderedVisible.indexOf(kind);
    return 10 + (rank < 0 ? 0 : rank);
  };
  const offsetFor = (kind: AiWindowKind): DFrameOffset => offsets[kind] ?? { x: 0, y: 0 };
  const boxFor = (kind: AiWindowKind): DFrameBox | null => boxes[kind] ?? null;
  const isMaximized = (kind: AiWindowKind): boolean => maximized === kind;

  const pendingApprovals = props.pendingApprovals;
  const terminalApproval = pendingApprovals.find(
    (approval) => approval.state === "pending" && approval.tool.startsWith("terminal.")
  ) ?? null;
  // The terminal window's observation body shows as many newest lines as its measured height
  // holds (the frame carries at most 80). The accepted default window keeps its 12-line view;
  // a tiled, resized or maximized terminal fills its height instead of leaving the extra space
  // empty. The approval strip at the bottom reserves its own 46px.
  // The narrow stacked page places an open Terminal as a 204px bottom deck via CSS; when no
  // explicit box/tile/solo applies, the observation line limit still has to know that height
  // so the newest lines are the ones that fit above the approval strip.
  const narrowDeckTerminal = typeof window.matchMedia === "function"
    ? window.matchMedia("(max-width: 860px)").matches
    : stageSize.w > 0 && stageSize.w < 760;
  const terminalWindowHeight = maximized === "terminal"
    ? stageSize.h
    : (boxes.terminal?.h ?? tileLayout.terminal?.h ?? (visible.length === 1 && visible[0] === "terminal" && stageSize.h > 0 ? Math.max(0, stageSize.h - 104) : narrowDeckTerminal ? 204 : null));
  const terminalLineLimit = terminalWindowHeight === null
    ? 12
    : Math.max(
        1,
        Math.min(
          80,
          Math.floor((terminalWindowHeight - 34 - 28 - 10 - (terminalApproval !== null ? 46 : 0) - 6) / 19)
        )
      );
  const plan = dPlanDisplay(view);
  const tabLabel = (window: AiWindowKind): string =>
    window === "browser"
      ? C.windowTabs.browser
      : window === "terminal"
        ? C.windowTabs.terminal
        : window === "files"
          ? C.windowTabs.files
          : window === "runs"
            ? (task !== null ? C.taskRunWindow : C.windowTabs.runs)
            : C.windowTabs.screen;
  const subLabel = (() => {
    if (task === null) return props.remote ? C.observe : C.desktopLocalStatus;
    const statusText = plan !== null
      ? C.stepOf(plan.handled, plan.total)
      : view !== null
        ? C.callsExecuted(view.executedCalls)
        : null;
    return [active !== null ? tabLabel(active) : null, props.remote ? C.observe : null, statusText]
      .filter((part): part is string => part !== null)
      .join(" · ");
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
  const terminalSessions = observeSessions(observation.ready, "terminal").length;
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

  const activeCall = aiCurrentCallView(view);
  const elapsedText = task !== null
    ? aiElapsedClock(aiElapsedMs(task.startedAtMs, task.state === "running" ? nowMs : task.endedAtMs ?? nowMs))
    : "";
  const browserReadOnly = !(handedOver && props.interactiveBrowser !== null);
  const terminalReadOnly = task !== null ? !(handedOver && props.interactiveTerminal !== null) : false;
  const browserInteractive = handedOver && props.interactiveBrowser !== null;
  const terminalInteractive = (task === null || handedOver) && props.interactiveTerminal !== null;

  const browserBody = (() => {
    if (browserInteractive) {
      return (
        <div className="page obs-page interactive-page" data-lf-interactive="browser">
          {props.interactiveBrowser}
        </div>
      );
    }
    if (task === null) return null;
    if (browserSlot !== null && browserSlot.frame !== null && browserSlot.frame.frame !== null && browserSlot.frame.frame.format === "image" && browserSlot.frame.frame.data !== undefined) {
      const body = browserSlot.frame.frame;
      const src = `data:${body.mime ?? "image/png"};base64,${body.data ?? ""}`;
      return (
        <div className="page obs-page" data-lf-obs="browser" data-lf-obs-frame="image" data-lf-obs-session={browserPrimary?.sessionId ?? ""}>
          <div className="obs-badges" data-lf-observe-label="true"><i aria-hidden="true" />{C.observeBrowser} · {C.observeNoInput}</div>
          <img className="obs-frame" src={src} alt={`${C.observeBrowser}`} draggable={false} />
          <span className="obs-status" data-lf-obs-updated="true">
            {browserSlot.note !== null ? `${browserSlot.note} · ` : ""}{dClockSeconds(browserSlot.frame.atMs ?? observation.updatedAtMs)}
          </span>
        </div>
      );
    }
    const ph = browserSlot?.placeholder ?? { kind: "waiting" as const, title: C.waitingFrame, note: C.observeNoInput };
    return (
      <div className="page obs-page" data-lf-obs="browser" data-lf-obs-placeholder-kind={ph.kind}>
        <ObsPlaceholder
          title={ph.title}
          note={props.remote ? `${C.observe} · ${C.remoteListPending}` : ph.note}
          retry={ph.kind === "error" || ph.kind === "unavailable" ? props.onObserveRetry : undefined}
        />
      </div>
    );
  })();

  const terminalBody = (() => {
    if (task === null) {
      if (props.interactiveTerminal !== null) {
        return (
          <div className="lf-win-body" data-lf-interactive="terminal">
            {props.interactiveTerminal}
          </div>
        );
      }
      return <div className="term-body" data-lf-obs="terminal" data-lf-obs-placeholder-kind="empty"><ObsPlaceholder dark title={C.localTerminalTitle} note={C.emptyHint} /></div>;
    }
    if (terminalInteractive) {
      return (
        <div className="lf-win-body" data-lf-interactive="terminal">
          {props.interactiveTerminal}
        </div>
      );
    }
    if (terminalSlot !== null && terminalSlot.frame !== null && terminalSlot.frame.frame !== null && terminalSlot.frame.frame.format !== "image") {
      const frame = terminalSlot.frame.frame;
      const text = frame.text ?? frame.tail ?? "";
      return (
        <>
          <div className="obs-caption" data-lf-observe-label="true">
            <b>{C.observeTerminal(terminalOrdinal)}</b>
            <span>{terminalSlot.note !== null ? `${terminalSlot.note} · ` : ""}{dClockSeconds(terminalSlot.frame.atMs ?? observation.updatedAtMs)}</span>
          </div>
          <div className="term-body" data-lf-obs="terminal" data-lf-obs-frame="text">
            {text !== "" ? <TerminalLines text={text} limit={terminalLineLimit} /> : (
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
          note={props.remote ? `${C.observe} · ${C.remoteListPending}` : ph.note}
          retry={ph.kind === "error" || ph.kind === "unavailable" ? props.onObserveRetry : undefined}
        />
      </div>
    );
  })();

  const filesBody = props.remote
    ? <ObsPlaceholder title={C.filesWindow} note={C.remoteReadOnly} />
    : (props.embeddedFiles ?? <ObsPlaceholder title={C.filesWindow} note={C.loading} />);
  const runsBody = props.embeddedRuns ?? <ObsPlaceholder title={C.runsWindow} note={C.loading} />;
  const screenBody = props.remote
    ? <ObsPlaceholder title={C.screenWindow} note={C.remoteReadOnly} />
    : (props.embeddedScreen ?? <ObsPlaceholder title={C.screenWindow} note={C.loading} />);
  const taskRunBody = task !== null ? (
    <TaskRunWindow
      key={task.id}
      entries={taskRunList}
      selected={selectedTaskRun}
      remote={props.remote}
      loadRunRecord={props.remote ? null : props.loadRunRecord}
      onSelect={setRunPick}
      onOpenRuns={(runId) => props.onOpenLocalTool("runs", { runId })}
    />
  ) : null;

  const windowTitle = (kind: AiWindowKind): ReactNode => {
    if (kind === "browser") {
      return (<>{C.browserSession} {browserTitle !== "" && <span className="dim">— {browserTitle}</span>}</>);
    }
    if (kind === "terminal") {
      if (task === null) return (<>{C.localTerminalTitle}</>);
      return (<>{C.terminalSession(terminalOrdinal)} {terminalCommand !== null && <span className="dim">— {terminalCommand}</span>}</>);
    }
    if (kind === "files") return task === null ? (<>{C.localFilesTitle}</>) : (<>{C.filesWindow} <span className="dim">— {props.remote ? C.observe : C.localTag}</span></>);
    if (kind === "runs") {
      if (task === null) return (<>{C.localRunsTitle}</>);
      const label = selectedTaskRun !== null ? C.taskRunLabel(selectedTaskRun.ordinal) : C.taskRunWindow;
      const hint = selectedTaskRun?.runId || selectedTaskRun?.commandHint || "";
      return (<>{label} {hint !== "" && <span className="dim">— {hint}</span>}</>);
    }
    return task === null ? (<>{C.localScreenTitle}</>) : (<>{C.screenWindow} <span className="dim">— {props.remote ? C.observe : C.localTag}</span></>);
  };

  const windowAria = (kind: AiWindowKind): string => {
    if (kind === "browser") return C.browserSession;
    if (kind === "terminal") return task === null ? C.localTerminalTitle : C.terminalSession(terminalOrdinal);
    if (kind === "files") return C.filesWindow;
    if (kind === "runs") return task === null ? C.runsWindow : (selectedTaskRun !== null ? C.taskRunLabel(selectedTaskRun.ordinal) : C.taskRunWindow);
    return C.screenWindow;
  };

  const windowNode = (kind: AiWindowKind): ReactNode => {
    const pill = kind === "browser" ? browserPill : kind === "terminal" ? terminalPill : null;
    const children = (() => {
      if (kind === "browser") {
        return (
          <>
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
                  <span className="u">{task === null ? C.localTag : C.waitingFrame}</span>
                )}
                <span className="uai">AI</span>
              </div>
              <div className="bavatar" aria-hidden="true" />
            </div>
            {browserBody}
          </>
        );
      }
      if (kind === "terminal") {
        return (
          <>
            {terminalBody}
            {task !== null && terminalApproval !== null && !handedOver && (
              <div className="term-approve" data-lf-term-approve="true">
                <b>{C.pendingTag}</b> · {C.approvalWaitingHint}
              </div>
            )}
          </>
        );
      }
      if (kind === "runs" && task !== null) return taskRunBody;
      const bodyClass = kind === "files" || kind === "runs" ? "lf-win-body lf-win-record" : "lf-win-body";
      return <div className={bodyClass} data-lf-embedded={kind}>{kind === "files" ? filesBody : kind === "runs" ? runsBody : screenBody}</div>;
    })();
    return (
      <DWindowFrame
        key={kind}
        kind={kind}
        title={windowTitle(kind)}
        ariaLabel={windowAria(kind)}
        pill={pill}
        readOnly={kind === "browser" ? browserReadOnly : kind === "terminal" ? terminalReadOnly : task !== null || props.remote}
        active={active === kind}
        maximized={isMaximized(kind)}
        offset={offsetFor(kind)}
        box={boxFor(kind)}
        tile={tileLayout[kind] ?? null}
        zIndex={zIndexFor(kind)}
        onFocus={activate}
        onClose={closeWindow}
        onMinimize={minimizeWindow}
        onToggleMaximize={toggleMaximize}
        onOffset={setWindowOffset}
        onBox={setWindowBox}
      >
        {children}
      </DWindowFrame>
    );
  };

  const idle = (() => {
    if (visible.length > 0) return null;
    const available = task !== null ? aiWindows.length > 0 : false;
    if (task === null) {
      if (props.remote) {
        return <DIdleCard title={C.desktopRemoteIdleTitle} body={C.desktopRemoteIdleBody} />;
      }
      return (
        <DIdleCard
          title={C.desktopIdleTitle}
          body={C.desktopIdleBody}
          action={<button type="button" className="desk-idle-btn" data-lf-browser-access="true" onClick={props.onOpenMCP}>{C.viewAccess}</button>}
          hint={localApps.length > 0 ? C.desktopIdleLocalHint : undefined}
        />
      );
    }
    if (available) {
      return <DIdleCard title={C.desktopHiddenTitle} body={C.desktopHiddenBody} />;
    }
    if (task.state === "completed" || task.state === "aborted" || task.state === "expired") {
      return <DIdleCard title={C.desktopEndedTitle} body={C.desktopEndedBody} />;
    }
    const hasLocalOnlyActivity = (view?.cards.length ?? 0) > 0 || task.sessions.length > 0;
    if (hasLocalOnlyActivity) {
      return <DIdleCard title={C.desktopNoWindowsTitle} body={C.desktopNoWindowsBody} />;
    }
    return <DIdleCard title={C.desktopWaitingTitle} body={C.desktopWaitingBody} />;
  })();

  const dockPending = pendingApprovals.filter((approval) => approval.state === "pending" && approval.tool.startsWith("terminal.")).length;
  const dockBadge = dockPending > 0 ? dockPending : terminalSessions > 0 ? terminalSessions : 0;
  const dockLabelFor = (kind: AiWindowKind): string => {
    if (task === null) {
      if (kind === "terminal") return C.dockLocalTerminal;
      if (kind === "files") return C.dockLocalFiles;
      if (kind === "runs") return C.dockLocalRuns;
      return C.dockLocalScreen;
    }
    if (kind === "browser") return C.dockBrowser;
    if (kind === "terminal") return C.dockTerminal;
    if (kind === "files") return C.dockFiles;
    if (kind === "runs") return C.dockTaskRun;
    return C.dockScreen;
  };
  const dockClassFor = (kind: AiWindowKind): string => (kind === "screen" ? "preview" : kind);

  const missionStepText = task === null
    ? C.desktopLocalStatus
    : plan !== null
      ? C.stepOf(plan.handled, plan.total)
      : view !== null
        ? C.callsExecuted(view.executedCalls)
        : C.operationDisplay;

  const missionCard = props.missionOpen && task !== null && aiWindows.length > 0 ? (
    <div className="mc-overlay" data-lf-mission="true" role="region" aria-label={C.windowOverview}>
      <div className="mc-head">
        <div className="mc-title">
          {C.windowOverview}
          <kbd>Esc</kbd>
        </div>
        <div className="mc-sub">
          {C.aiMode}: {active !== null ? tabLabel(active) : C.operationDisplay} · {missionStepText}
        </div>
      </div>
      <button type="button" className="mc-close" data-lf-mission-close="true" aria-label={C.closeWindow} onClick={props.onCloseMission}>×</button>
      <div className="mc-grid mc-desktop-grid">
        {aiWindows.length === 0 ? (
          <div className="mc-empty">{C.noWindowOverview}</div>
        ) : aiWindows.map((kind) => {
          const open = openAi.includes(kind);
          const visibleNow = visibleAi.includes(kind);
          const stateText = visibleNow ? C.windowOpen : open ? C.windowMinimized : C.windowClosed;
          return (
            <button
              key={kind}
              type="button"
              className={"mccard d-mc-card" + (active === kind ? " sel" : "")}
              data-lf-mission-card={kind}
              data-lf-mission-open={visibleNow ? "true" : "false"}
              onClick={() => {
                openOrFocus(kind);
                props.onCloseMission();
              }}
            >
              <div className="mc-label">
                <span className="l">
                  <DDesktopIcon kind={kind} />
                  {windowTitle(kind)}
                </span>
                <span className="ai-dot"><i />{stateText}</span>
              </div>
              <div className="d-mc-preview">
                {kind === "browser" && browserSlot?.frame?.frame?.format === "image" && browserSlot.frame.frame.data !== undefined ? (
                  <img src={`data:${browserSlot.frame.frame.mime ?? "image/png"};base64,${browserSlot.frame.frame.data}`} alt="" draggable={false} />
                ) : kind === "terminal" && terminalSlot?.frame?.frame?.format !== "image" && (terminalSlot?.frame?.frame?.text ?? terminalSlot?.frame?.frame?.tail ?? "") !== "" ? (
                  <TerminalLines text={terminalSlot?.frame?.frame?.text ?? terminalSlot?.frame?.frame?.tail ?? ""} limit={7} />
                ) : kind === "runs" && task !== null && (selectedTaskRun?.frame?.frame?.tail ?? selectedTaskRun?.frame?.frame?.text ?? "") !== "" ? (
                  <TerminalLines text={selectedTaskRun?.frame?.frame?.tail ?? selectedTaskRun?.frame?.frame?.text ?? ""} limit={7} />
                ) : (
                  <span className="d-mc-empty">{C.windowPreview}</span>
                )}
              </div>
            </button>
          );
        })}
      </div>
      <div className="mc-note">
        <span className="pill"><i aria-hidden="true" />{C.windowOverviewNote}</span>
      </div>
    </div>
  ) : null;

  const showMissionButton = task !== null && aiWindows.length > 0;
  const showLocalTools = task !== null && !props.remote;

  return (
    <main className="stagewrap" id="main" tabIndex={-1} data-lf-main="true" data-lf-stage="true">
      <div className="stagebar">
        <div className="sb-left">
          <span className="sb-title">{C.operationDisplay}</span>
          <span className="sb-sub" data-lf-stage-sub="true">{subLabel}</span>
        </div>
        {task !== null && aiWindows.length > 0 && (
          <div className="win-tabs" role="tablist" aria-label={C.windowTabsLabel}>
            {DESKTOP_WINDOW_ORDER.filter((window) => aiWindows.includes(window)).map((window) => (
              <button
                key={window}
                type="button"
                role="tab"
                aria-selected={active === window}
                className={"wtab" + (active === window ? " on" : "")}
                data-lf-window-tab={window}
                data-lf-window-tab-active={active === window ? "true" : "false"}
                data-lf-window-tab-open={openAi.includes(window) ? "true" : "false"}
                onClick={() => openOrFocus(window)}
              >
                <DDesktopIcon kind={window} />
                {tabLabel(window)}
                <i className="dot" aria-hidden="true" />
              </button>
            ))}
          </div>
        )}
        <div className="sb-right">
          {showLocalTools && (
            <button
              type="button"
              className="localtool"
              data-lf-local-tools-open="true"
              aria-label={C.localToolHint}
              title={`${C.localToolHint} · ${C.localToolsTag}`}
              onClick={() => props.onOpenLocalTool("terminal")}
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" width="14" height="14" aria-hidden="true">
                <rect x="3" y="4" width="18" height="16" rx="2.5" />
                <path d="M7 9l3 3-3 3M13 15h4" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
              <span>{C.localToolHint}</span>
            </button>
          )}
          {task !== null && aiWindows.length > 0 && (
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
          )}
          {showMissionButton && (
            <button type="button" className="iconbtn" data-lf-mission-open="true" aria-label={C.windowOverview} title={C.windowOverview} onClick={props.onOpenMission}>
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" width="15" height="15" aria-hidden="true">
                <path d="M9 4H5a1 1 0 0 0-1 1v4M15 4h4a1 1 0 0 1 1 1v4M9 20H5a1 1 0 0 1-1-1v-4M15 20h4a1 1 0 0 0 1-1v-4" strokeLinecap="round" />
              </svg>
            </button>
          )}
        </div>
      </div>

      <div
        className={"stage" + (props.missionOpen ? " mission-open" : "")}
        data-lf-stage-surface="true"
        data-lf-solo-window={visible.length === 1 ? visible[0] : undefined}
        ref={stageRef}
      >
        {idle}
        {visible.map((kind) => windowNode(kind))}
        {missionCard}

        {dockApps.length > 0 && (
          <div className="dock" data-lf-dock="true" data-lf-dock-active={active ?? ""} data-lf-dock-mode={task === null ? "local" : "ai"} role="toolbar" aria-label={C.dockLabel}>
            {dockApps.map((kind) => {
              const isOpen = task !== null ? openAi.includes(kind) : openLocal.has(kind);
              const isActive = active === kind;
              const badge = task !== null && kind === "terminal" ? dockBadge : 0;
              return (
                <button
                  key={kind}
                  type="button"
                  className={`dicon ${dockClassFor(kind)}${isOpen ? " open" : ""}${isActive ? " active" : ""}`}
                  data-lf-dock-btn={kind}
                  aria-label={dockLabelFor(kind)}
                  aria-pressed={isActive}
                  onClick={() => openOrFocus(kind)}
                >
                  <DDesktopIcon kind={kind} />
                  <span className="dot" aria-hidden="true" />
                  {badge > 0 && <span className="num" data-lf-dock-badge="true">{badge}</span>}
                  <span className="tip">{dockLabelFor(kind)}</span>
                </button>
              );
            })}
            {task !== null && aiWindows.length > 0 && (
              <>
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
              </>
            )}
          </div>
        )}

        <div className="stage-caption" data-lf-stage-caption="true">
          <span className="dot" aria-hidden="true" />
          {task === null ? (
            <>
              <b>{C.desktopLocalStatus}</b>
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
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const openerRef = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (!props.endDialogOpen) return;
    openerRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setOutcome("completed");
    setReason("");
    inputRef.current?.focus();
    return () => {
      if (openerRef.current !== null && document.contains(openerRef.current)) openerRef.current.focus();
    };
  }, [props.endDialogOpen]);
  if (!props.endDialogOpen) return null;
  const onDialogKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      if (!props.endBusy) props.onCloseEnd();
      return;
    }
    if (event.key !== "Tab") return;
    const root = dialogRef.current;
    if (root === null) return;
    const focusables = Array.from(
      root.querySelectorAll<HTMLElement>('button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])')
    ).filter((element) => element.getClientRects().length > 0);
    if (focusables.length === 0) {
      event.preventDefault();
      return;
    }
    const first = focusables[0]!;
    const last = focusables[focusables.length - 1]!;
    const active = document.activeElement;
    if (event.shiftKey) {
      if (active === first || !(active instanceof Node) || !root.contains(active)) {
        event.preventDefault();
        last.focus();
      }
    } else if (active === last || !(active instanceof Node) || !root.contains(active)) {
      event.preventDefault();
      first.focus();
    }
  };
  return (
    <div className="d-dialog-backdrop" data-lf-end-dialog="true" role="presentation" onClick={(event) => { if (event.target === event.currentTarget && !props.endBusy) props.onCloseEnd(); }}>
      <div ref={dialogRef} className="d-dialog" role="dialog" aria-modal="true" aria-labelledby="d-end-title" onKeyDown={onDialogKeyDown}>
        <div className="d-dialog-head">
          <h2 id="d-end-title">{C.endDialogTitle}</h2>
          <p>{C.endDialogNote}</p>
        </div>
        <div className="d-dialog-body">
          <div className="d-dialog-choice" role="group" aria-label={C.endOutcomeLabel}>
            <button type="button" className={outcome === "completed" ? "on" : ""} data-lf-end-outcome="completed" aria-pressed={outcome === "completed"} onClick={() => setOutcome("completed")}>
              <b>{C.markCompleted}</b>
              <span>{C.endCompletedNote}</span>
            </button>
            <button type="button" className={outcome === "aborted" ? "on" : ""} data-lf-end-outcome="aborted" aria-pressed={outcome === "aborted"} onClick={() => setOutcome("aborted")}>
              <b>{C.abort}</b>
              <span>{C.endAbortedNote}</span>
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
  C = useAiCopy();
  if (props.pageContent != null) {
    return (
      <>
        <DTopbar {...props} />
        <div className="body page-mode" data-lf-body="true" data-lf-page-mode="true">
          <DRail {...props} />
          <main className="d-page-main" id="main" tabIndex={-1} data-lf-main="true" data-lf-page-main="true">
            {props.pageContent}
          </main>
        </div>
        <DEndDialog {...props} />
      </>
    );
  }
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
