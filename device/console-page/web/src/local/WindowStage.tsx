/**
 * The operation-display stage (design/page.md §1.2, §2.2, §3.5): stagebar (title + step, window
 * tablist, follow switch, Mission Control trigger), the neutral silver-glass stage with the
 * focused window chrome (traffic lights kept as the mockup's tiny exception, neutral window bar,
 * state pill), the monochrome Dock and the Mission Control overlay.
 *
 * Window modes:
 *  - `tab`: no selected task — the stage shows this machine's normal tab body (`data-lf-tab-body`
 *    supplied by the page); there is no window strip and the Dock jumps between destinations;
 *  - `task`: a task is selected — the focused window's mapped destination body renders inside a
 *    neutral window frame; Browser→screen, Terminal→terminal, Files→files, Runs→runs. The window
 *    tablist is a true tablist and never uses `aria-current`.
 *
 * `跟随 AI` is a switch: on, the page follows `aiFollowTarget`; clicking a window tab, Dock icon or
 * Mission Control card locks focus to that window (the page sets follow=false). Alt+1..5 and Alt+M
 * work unless a text field, terminal or dialog owns the key; Esc pauses only when the page passes
 * `onEscapePause` (P4; no half-wired shortcut in P1).
 */
import { useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { AI_COPY } from "./localAiCopy";
import type { AiLiveStatus, AiTask, AiTaskView, AiWindowKind } from "./localAiModel";
import type { LocalTab } from "../localRoutes";
import { MissionControl, type MissionWindow } from "./MissionControl";
import {
  BrowserIcon,
  FilesIcon,
  MissionIcon,
  RunsIcon,
  TerminalIcon
} from "./aiIcons";

export type WindowStageProps = {
  mode: "tab" | "task";
  tab: LocalTab;
  tabLabel: string;
  tabBody: ReactNode;
  task: AiTask | null;
  taskView: AiTaskView | null;
  windows: readonly AiWindowKind[];
  focusedWindow: AiWindowKind;
  /** The window highlighted in the Dock in tab mode (`null` when the tab is not a window). */
  activeDockWindow: AiWindowKind | null;
  follow: boolean;
  onFocusWindow: (window: AiWindowKind) => void;
  onDockWindow: (window: AiWindowKind) => void;
  onToggleFollow: () => void;
  remote: boolean;
  paused: boolean;
  liveStatus: AiLiveStatus;
  pendingApprovals: number;
  onEscapePause?: () => void;
};

function DockIcon({ window }: { window: AiWindowKind }) {
  if (window === "browser" || window === "screen") return <BrowserIcon size={19} />;
  if (window === "terminal") return <TerminalIcon size={19} />;
  if (window === "files") return <FilesIcon size={19} />;
  return <RunsIcon size={19} />;
}

const DOCK_WINDOWS: readonly AiWindowKind[] = ["browser", "terminal", "files", "runs"];

function missionWindows(windows: readonly AiWindowKind[]): MissionWindow[] {
  return windows.map((window) => ({
    window,
    tab: AI_COPY.windowTabs[window],
    label:
      window === "browser"
        ? AI_COPY.browserSession
        : window === "terminal"
          ? AI_COPY.terminalSession(1)
          : window === "files"
            ? AI_COPY.filesWindow
            : window === "runs"
              ? AI_COPY.runsWindow
              : AI_COPY.screenWindow
  }));
}

function windowTitleOf(window: AiWindowKind, task: AiTask | null): string {
  const name = task !== null ? task.title || AI_COPY.untitledTask : AI_COPY.untitledTask;
  if (window === "browser") return `${AI_COPY.browserSession} — ${name}`;
  if (window === "terminal") return `${AI_COPY.terminalSession(1)} — ${name}`;
  if (window === "files") return `${AI_COPY.filesWindow} — ${name}`;
  if (window === "runs") return `${AI_COPY.runsWindow} — ${name}`;
  return `${AI_COPY.screenWindow} — ${name}`;
}

function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  if (target.closest("input, textarea, select, [contenteditable='true'], .xterm, [role='dialog']") !== null) return true;
  if (target.closest("[data-lf-mission-control]") !== null) return true;
  return false;
}

export function WindowStage(props: WindowStageProps) {
  const {
    mode,
    tab,
    tabLabel,
    tabBody,
    task,
    taskView,
    windows,
    focusedWindow,
    activeDockWindow,
    follow,
    onFocusWindow,
    onDockWindow,
    onToggleFollow,
    remote,
    paused,
    pendingApprovals,
    onEscapePause
  } = props;
  const [missionOpen, setMissionOpen] = useState(false);
  const openerRef = useRef<HTMLElement | null>(null);
  const tablistRef = useRef<HTMLDivElement>(null);

  const openMission = () => {
    openerRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setMissionOpen(true);
  };
  const closeMission = () => {
    setMissionOpen(false);
    openerRef.current?.focus?.();
  };
  const selectMission = (window: AiWindowKind) => {
    setMissionOpen(false);
    openerRef.current?.focus?.();
    onDockWindow(window);
  };

  const dockWindows = mode === "task" ? windows : DOCK_WINDOWS;
  const dockActive = mode === "task" ? focusedWindow : activeDockWindow;

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (missionOpen) return;
      if (isTypingTarget(event.target)) return;
      if (event.altKey && !event.ctrlKey && !event.metaKey) {
        if (event.key.toLowerCase() === "m") {
          event.preventDefault();
          openMission();
          return;
        }
        const index = Number(event.key);
        if (Number.isInteger(index) && index >= 1 && index <= 5) {
          const window = dockWindows[index - 1];
          if (window !== undefined) {
            event.preventDefault();
            onDockWindow(window);
          }
        }
        return;
      }
      if (event.key === "Escape" && onEscapePause !== undefined && mode === "task" && task?.state === "running" && !paused) {
        event.preventDefault();
        onEscapePause();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  });

  const stepPart =
    mode === "task" && taskView !== null && taskView.hasPlan && taskView.progress !== null && taskView.currentStep !== null
      ? `${AI_COPY.stepOf(taskView.currentStep + 1, taskView.progress.total)}`
      : null;
  const subParts: string[] = [];
  if (mode === "task") {
    subParts.push(AI_COPY.windowTabs[focusedWindow]);
    if (stepPart !== null) subParts.push(stepPart);
    if (remote) subParts.push(AI_COPY.observe);
  } else {
    subParts.push(tabLabel);
  }
  const winPill = remote
    ? AI_COPY.observe
    : task?.state === "handed_over"
      ? AI_COPY.youTookOver
      : paused
        ? AI_COPY.aiPaused
        : task?.aiDetached
          ? AI_COPY.aiDetached
          : AI_COPY.aiControl;
  const winPillTone = remote || paused || task?.state === "handed_over" || task?.aiDetached ? "wait" : undefined;

  const onTabListKey = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (mode !== "task" || windows.length === 0) return;
    const current = Math.max(0, windows.indexOf(focusedWindow));
    let next: number | null = null;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") next = (current + 1) % windows.length;
    else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = (current - 1 + windows.length) % windows.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = windows.length - 1;
    if (next === null) return;
    event.preventDefault();
    const window = windows[next]!;
    onFocusWindow(window);
    const buttons = tablistRef.current?.querySelectorAll<HTMLButtonElement>("[data-lf-window-tab]");
    buttons?.[next]?.focus();
  };

  return (
    <>
      <div className="lf-stagebar" data-lf-stagebar="true">
        <div className="lf-stagebar-left">
          <span className="lf-stagebar-title">{AI_COPY.operationDisplay}</span>
          <span className="lf-stagebar-sub" data-lf-stagebar-sub="true">
            {subParts.join(" · ")}
            {mode === "task" && task !== null ? ` · ${task.title || AI_COPY.untitledTask}` : ""}
          </span>
        </div>
        <div className="lf-stagebar-right">
          {mode === "task" && windows.length > 0 ? (
            <div
              className="lf-window-tabs"
              role="tablist"
              aria-label={AI_COPY.windowTabsLabel}
              ref={tablistRef}
              data-lf-window-tabs="true"
              onKeyDown={onTabListKey}
            >
              {windows.map((window) => {
                const selected = window === focusedWindow;
                return (
                  <button
                    key={window}
                    type="button"
                    role="tab"
                    className="lf-wtab"
                    data-lf-window-tab={window}
                    aria-selected={selected}
                    tabIndex={selected ? 0 : -1}
                    onClick={() => onFocusWindow(window)}
                  >
                    <DockIcon window={window} />
                    {AI_COPY.windowTabs[window]}
                    <i className="lf-wtab-dot" aria-hidden="true" />
                  </button>
                );
              })}
            </div>
          ) : null}
          {mode === "task" ? (
            <button
              type="button"
              role="switch"
              className="lf-follow-btn"
              data-lf-follow="true"
              aria-checked={follow}
              aria-label={`${AI_COPY.followAi}${follow ? "" : " · " + AI_COPY.currentWindow}`}
              onClick={onToggleFollow}
            >
              <span className="lf-switch" aria-hidden="true" />
              {AI_COPY.followAi}
            </button>
          ) : null}
          <button
            type="button"
            className="lf-icon-btn"
            data-lf-mission-open="true"
            aria-label={AI_COPY.windowOverview}
            title={`${AI_COPY.windowOverview} · Alt+M`}
            onClick={openMission}
          >
            <MissionIcon size={15} />
          </button>
        </div>
      </div>

      <div className="lf-stage" data-lf-stage="true" data-lf-stage-mode={mode} data-lf-tab={tab}>
        {mode === "task" ? (
          <div className="lf-win" data-lf-window={focusedWindow}>
            <div className="lf-winbar" data-lf-winbar="true">
              <span className="lf-lights" aria-hidden="true">
                <i />
                <i />
                <i />
              </span>
              <span className="lf-win-title" data-lf-win-title="true">
                {windowTitleOf(focusedWindow, task)}
              </span>
              <span className="lf-win-pill" data-lf-win-pill={winPillTone ?? "ink"} data-kind={winPillTone ?? "ink"}>
                {winPill}
              </span>
            </div>
            <div className="lf-win-body" data-lf-win-body={focusedWindow}>
              {tabBody}
            </div>
          </div>
        ) : (
          <div className="lf-stage-body" data-lf-stage-body="true">
            {tabBody}
          </div>
        )}

        <nav className="lf-dock" data-lf-dock="true" aria-label={AI_COPY.dockLabel}>
          {dockWindows.map((window) => (
            <button
              key={window}
              type="button"
              className="lf-dock-btn"
              data-lf-dock={window}
              data-lf-dock-active={dockActive === window ? "true" : "false"}
              aria-label={AI_COPY.windowTabs[window]}
              title={AI_COPY.windowTabs[window]}
              onClick={() => onDockWindow(window)}
            >
              <DockIcon window={window} />
              <span className="lf-dock-dot" aria-hidden="true" />
            </button>
          ))}
          <span className="lf-dock-sep" aria-hidden="true" />
          <button
            type="button"
            className="lf-dock-btn lf-dock-mission"
            data-lf-dock="mission"
            aria-label={AI_COPY.windowOverview}
            title={`${AI_COPY.windowOverview} · Alt+M`}
            data-lf-mission-open="true"
            onClick={openMission}
          >
            <MissionIcon size={19} />
            {pendingApprovals > 0 ? (
              <span className="lf-dock-badge" data-lf-dock-badge="true" aria-label={AI_COPY.pendingCount(pendingApprovals)}>
                {pendingApprovals}
              </span>
            ) : null}
          </button>
        </nav>

        {missionOpen ? (
          <MissionControl
            open={missionOpen}
            windows={missionWindows(mode === "task" ? windows : DOCK_WINDOWS)}
            focusedWindow={mode === "task" ? focusedWindow : activeDockWindow ?? "browser"}
            task={mode === "task" ? task : null}
            remote={remote}
            paused={paused}
            onSelect={selectMission}
            onClose={closeMission}
          />
        ) : null}
      </div>
    </>
  );
}
