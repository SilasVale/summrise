/**
 * Shared types for the 2.2.14 desktop AI workbench (A/B/C designs, see
 * docs/design/2026-12-26-desktop-workbench.md and the evidence directory
 * /home/zss/lf-evidence/2.2.14-mockup/v2/).
 *
 * The new workbench replaces the AI-ops + stage body only: the topbar and rail are the same
 * D chrome, and the other rail destinations keep their inline pages. LocalApp builds
 * `DDesktopProps` and renders `DDesktopWorkbench` when no inline page is open.
 */
import type { AiCallView, AiTask, AiTaskView } from "./localAiModel";
import type { DWorkbenchProps } from "./DWorkbench";

/** The one latest observed output line for a running task (C1, bounded; never a full log). */
export type DesktopTail = {
  /** Latest non-empty output line, clamped to 160 characters. */
  line: string;
  /** When that line was observed (device/page clock), or null. */
  atMs: number | null;
  /** Tool of the call the tail came from, when known. */
  tool: string | null;
  /** The call's display title, when known. */
  title: string | null;
};

export type TaskTails = {
  phase: "idle" | "connecting" | "live" | "unavailable";
  /** Keyed by task id; absent when no line has been observed yet. */
  byTask: Record<string, DesktopTail>;
};

export type DesktopStatus = {
  tone: "operating" | "warn" | "muted" | "stale" | "idle";
  text: string;
};

/** Per-task facts the live strip and sidebar need; derived, never invented. */
export type DesktopTaskSummary = {
  task: AiTask;
  view: AiTaskView;
  /** Running, else waiting, else the latest call. */
  activeCall: AiCallView | null;
  failures: number;
  hasFailure: boolean;
  running: boolean;
  elapsedMs: number | null;
  tail: DesktopTail | null;
};

export type DesktopRunFacts = {
  startedAtMs: number | null;
  /** First observed output frame minus call start, ms; null when not observed. */
  firstLineMs: number | null;
  /** Observed tail size in bytes (a lower bound when the tail was truncated); null when none. */
  outputBytes: number | null;
  outputText: string;
  passed: number | null;
  total: number | null;
  lines: number;
  exitCode: number | null;
  timedOut: boolean;
  durationMs: number | null;
  stateWord: string;
  failed: boolean;
  running: boolean;
  /** Last observation frame time for this run; null when no frame. */
  updatedAtMs: number | null;
};

export type DDesktopExtras = {
  /** All known tasks, newest first (`aiTasksNewestFirst`). Remote targets use the group list. */
  allTasks: AiTask[];
  /** Bounded latest output lines for running tasks other than the selected one. */
  tails: TaskTails;
  /** Global topbar status (task count / failure / connection / idle), computed by LocalApp. */
  desktopStatus: DesktopStatus;
};

export type DDesktopProps = DWorkbenchProps & DDesktopExtras;
