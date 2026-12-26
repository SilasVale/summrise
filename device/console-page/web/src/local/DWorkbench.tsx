/**
 * Option D page chrome: the 52px topbar, the 68px labelled rail and the inline-page shell.
 *
 * Four rail destinations are real inline pages: AI 工作台, 本机 (工具/机器), 群组 (总览/机器/活动,
 * when joined) and 接入与策略. `LocalApp` renders this component for an inline page (`pageContent`)
 * and renders `DDesktopWorkbench` for the AI workbench itself; the old AI-ops/stage/approval/end
 * dialog bodies were removed in 2.2.14 with the operator-control removal (the new workbench is
 * read-only observation). The topbar shows the machine breadcrumb, the task picker, the global
 * status passed by the desktop workbench (or the per-task live chip on inline pages), the language
 * switch and the account menu. No page renders pause, approve/reject, takeover, handback, end or
 * cancel controls; those backend routes remain for API compatibility only.
 */
import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import logoUrl from "../logo.svg";
import { useAiCopy } from "./localAiCopy";
import {
  aiElapsedMs,
  type AiApproval,
  type AiInflightCall,
  type AiLiveStatus,
  type AiTask,
  type AiTaskView,
  type AiWindowKind
} from "./localAiModel";
import { dLiveChip } from "./dModel";
import type { RunRecord } from "../runFormat";
import type { ObserveState } from "./observeState";
import { useLocale } from "./locale";
import type { DesktopStatus } from "./dDesktopTypes";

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
/* ── Topbar ──────────────────────────────────────────────────────────────────────────────── */

export function DTopbar(props: DWorkbenchProps & { desktopStatus?: DesktopStatus }) {
  const C = useAiCopy();
  const [locale, setLocale] = useLocale();
  const { task, liveStatus, operatorPaused, nowMs } = props;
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
  // The desktop workbench passes one global status (all running tasks, failure, connection,
  // idle). Inline pages keep the per-task live chip; no page renders pause or mode chips.
  const globalStatus = props.desktopStatus;
  const statusClass =
    globalStatus === undefined
      ? liveClass
      : globalStatus.tone === "operating"
        ? ""
        : globalStatus.tone === "idle" || globalStatus.tone === "muted"
          ? "muted"
          : "warn";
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
          {globalStatus !== undefined ? (
            <span
              className={"livechip " + statusClass}
              role="status"
              data-lf-live-chip="true"
              data-lf-live-tone={globalStatus.tone}
            >
              <span className="d" aria-hidden="true" />
              {globalStatus.text}
            </span>
          ) : task !== null && live.tone !== "none" ? (
            <span className={"livechip " + liveClass} data-lf-live-chip="true" data-lf-live-tone={live.tone}>
              <span className="d" aria-hidden="true" />
              {live.text}
              {live.timer !== null && <b>{live.timer}</b>}
            </span>
          ) : null}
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

export function DRail(props: DWorkbenchProps) {
  const C = useAiCopy();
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

/* ── Workbench composition (inline pages) ─────────────────────────────────────────────────── */

export function DWorkbench(props: DWorkbenchProps) {
  return (
    <>
      <DTopbar {...props} />
      <div className="body page-mode" data-lf-body="true" data-lf-page-mode="true">
        <DRail {...props} />
        <main className="d-page-main" id="main" tabIndex={-1} data-lf-main="true" data-lf-page-main="true">
          {props.pageContent}
        </main>
      </div>
    </>
  );
}
