/**
 * Mission Control (design/page.md §3.5): the window overview overlay opened by the Dock grid
 * button or Alt+M. It is a switcher, not a surface and never an address: it lists the task's
 * windows (Browser/Terminal/Files/Runs) as cards, the selected one carries the ink border + ring,
 * click/Enter switches to it and closes, arrows move, Tab stays inside, Esc closes and returns
 * focus to the opener. No card uses `aria-current` — selection is `data-lf-mc-selected` and
 * `aria-pressed`.
 *
 * P1 shows the window cards with their labels and state (no frame claims); P3 replaces the card
 * body with the cached observation frame ("waiting for first frame" / "no frame" / gap).
 */
import { useEffect, useRef, useState } from "react";
import { AI_COPY } from "./localAiCopy";
import type { AiTask, AiWindowKind } from "./localAiModel";

export type MissionWindow = {
  window: AiWindowKind;
  /** Visible window tab noun: Browser, Terminal, Files, Runs. */
  tab: string;
  /** Session label (`浏览器会话`, `终端会话 #1`, …). */
  label: string;
};

export type MissionControlProps = {
  open: boolean;
  windows: MissionWindow[];
  focusedWindow: AiWindowKind;
  task: AiTask | null;
  remote: boolean;
  paused: boolean;
  onSelect: (window: AiWindowKind) => void;
  onClose: () => void;
};

export function MissionControl({ open, windows, focusedWindow, task, remote, paused, onSelect, onClose }: MissionControlProps) {
  const dialogRef = useRef<HTMLDivElement>(null);
  const cardRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const initial = Math.max(0, windows.findIndex((entry) => entry.window === focusedWindow));
  const [activeIndex, setActiveIndex] = useState(initial);

  useEffect(() => {
    if (!open) return;
    setActiveIndex(Math.max(0, windows.findIndex((entry) => entry.window === focusedWindow)));
  }, [open, focusedWindow, windows]);

  useEffect(() => {
    if (open) cardRefs.current[activeIndex]?.focus();
  }, [open, activeIndex]);

  if (!open) return null;
  const stateText = (window: AiWindowKind): string => {
    void window;
    if (task === null) return AI_COPY.currentWindow;
    if (remote) return AI_COPY.observe;
    if (task.state === "handed_over") return AI_COPY.youTookOver;
    if (paused) return AI_COPY.aiPaused;
    return AI_COPY.aiControl;
  };
  const move = (next: number) => {
    if (windows.length === 0) return;
    setActiveIndex(((next % windows.length) + windows.length) % windows.length);
  };
  const onKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onClose();
      return;
    }
    if (event.key === "Tab") {
      event.preventDefault();
      move(activeIndex + (event.shiftKey ? -1 : 1));
      return;
    }
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      event.preventDefault();
      move(activeIndex + 1);
      return;
    }
    if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      event.preventDefault();
      move(activeIndex - 1);
      return;
    }
    if (event.key === "Home") {
      event.preventDefault();
      move(0);
      return;
    }
    if (event.key === "End") {
      event.preventDefault();
      move(windows.length - 1);
      return;
    }
    if (event.key === "Enter" || event.key === " ") {
      if (document.activeElement instanceof HTMLButtonElement && dialogRef.current?.contains(document.activeElement)) return;
      const entry = windows[activeIndex];
      if (entry !== undefined) {
        event.preventDefault();
        onSelect(entry.window);
      }
    }
  };

  return (
    <div className="lf-mc-scrim" data-lf-mission-control="true" data-lf-mission-open="true">
      <div
        className="lf-mc"
        role="dialog"
        aria-modal="true"
        aria-label={AI_COPY.windowOverview}
        ref={dialogRef}
        onKeyDown={onKeyDown}
        data-lf-mc-dialog="true"
      >
        <div className="lf-mc-head">
          <span className="lf-mc-title" data-lf-mc-title="true">
            <svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
              <rect x="3.5" y="4.5" width="7.2" height="6.2" rx="1.6" />
              <rect x="13.3" y="4.5" width="7.2" height="6.2" rx="1.6" />
              <rect x="3.5" y="13.3" width="7.2" height="6.2" rx="1.6" />
              <rect x="13.3" y="13.3" width="7.2" height="6.2" rx="1.6" />
            </svg>
            {AI_COPY.windowOverview}
            <kbd>Alt+M</kbd>
          </span>
          <span className="lf-mc-sub">{AI_COPY.missionControlHint}</span>
        </div>
        <div className="lf-mc-grid" role="group" aria-label={AI_COPY.windowTabsLabel}>
          {windows.map((entry, index) => {
            const selected = entry.window === focusedWindow;
            return (
              <button
                key={entry.window}
                type="button"
                className="lf-mc-card"
                ref={(element) => {
                  cardRefs.current[index] = element;
                }}
                data-lf-mc-window={entry.window}
                data-lf-mc-selected={selected ? "true" : "false"}
                aria-pressed={selected}
                tabIndex={index === activeIndex ? 0 : -1}
                onFocus={() => setActiveIndex(index)}
                onClick={() => onSelect(entry.window)}
              >
                <span className="lf-mc-card-head">
                  <span>{entry.tab}</span>
                  <span className="lf-mc-card-tag">{stateText(entry.window)}</span>
                </span>
                <span className="lf-mc-card-body">
                  <span className="lf-mc-card-kicker">{entry.label}</span>
                  <span className="lf-mc-card-title">{task !== null ? task.title || AI_COPY.untitledTask : entry.tab}</span>
                  <span className="lf-mc-card-state" data-lf-mc-preview={entry.window}>
                    {task !== null ? AI_COPY.windowPreview : AI_COPY.windowPreviewTab}
                  </span>
                </span>
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
}
