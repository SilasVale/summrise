/**
 * 2.2.14 desktop workbench — the stage column (design A multi-task, B single-task, C states).
 *
 * The stage is a read-only observation surface: the main Run window (streaming tail, execution
 * facts, honest failure/ended state), read-only Browser/Terminal observation windows, the live
 * strip of other running tasks, the execution film, the task-window Dock / idle local-tool Dock
 * and the `窗口总览` overlay. There is no human-intervention control here: no pause/resume,
 * approval, takeover/handback, end, cancel or retry. Window controls (`— □ ×`) and Dock/tab
 * switches are view-only; they never write to the task.
 *
 * Copy is bilingual through a local `desktopCopy` table keyed by `useLocale()`. Shared task
 * selection, follow state and window focus are owned by `LocalApp` and passed through
 * `DDesktopProps`; this component only derives what it displays via `dDesktopModel`.
 */
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode
} from "react";
import { useLocale, type Locale } from "./locale";
import {
  aiElapsedClock,
  type AiCallView,
  type AiTaskState,
  type AiWindowKind
} from "./localAiModel";
import type { DDesktopProps, DesktopRunFacts, DesktopTaskSummary, TaskTails } from "./dDesktopTypes";
import {
  desktopPlaywrightProgress,
  desktopRunFacts,
  desktopRunningTasks,
  desktopSelectedSummary,
  desktopTaskSummaries
} from "./dDesktopModel";
import { bytes, commandLine, type RunRecord } from "../runFormat";
import { defaultTaskRun, taskRunEntries, type TaskRunEntry } from "./taskRuns";
import { observePrimaryBrowser, observePrimaryTerminal, type ObserveState } from "./observeState";
import { dClockSeconds, dBrowserAddress, dBrowserTitle, dFrameSlot, dTerminalCommand } from "./dModel";
import { readableArg } from "./DWorkbench";

// ── Copy (bilingual; AI data — task titles, tool names, output — is never translated) ────────

const desktopCopyZh = {
  operating: "操作显示",
  subMulti: "多任务 · 主舞台显示当前活跃任务",
  subSingle: "单任务 · 主舞台显示当前运行",
  subIdle: "空闲 · 等待 AI 任务",
  subEnded: "已结束 · 保留最后画面",
  subNoTask: "等待选择任务",
  followAi: "跟随 AI",
  followOn: "已开启",
  pinned: (task: string) => (task === "" ? "固定" : `固定 · ${task}`),
  followOnAria: "跟随 AI：已开启；点击后固定当前任务",
  followOffAria: (task: string) => `固定：${task}；恢复跟随`,
  resumeFollow: "恢复跟随",
  localTools: "本机工具",
  localToolsAria: "打开本机工具抽屉（终端 / 文件 / Runs / 屏幕只读）",
  fullscreenAria: "全屏（仅视图，不影响 AI 任务）",
  exitFullscreenAria: "退出全屏（仅视图，不影响 AI 任务）",
  tabsLabel: "当前任务窗口标签",
  run: "运行",
  browser: "Browser",
  terminal: "Terminal",
  windowOverview: "窗口总览",
  overviewNote: "仅视图切换，不影响 AI 任务",
  overviewShown: "当前显示",
  overviewHidden: "已收起",
  overviewClose: "关闭窗口总览",
  close: "关闭",
  minimizeAria: "最小化窗口（仅视图，不影响 AI 任务）",
  maximizeAria: "最大化窗口（仅视图，不影响 AI 任务）",
  restoreAria: "还原窗口（仅视图，不影响 AI 任务）",
  closeAria: "关闭窗口（仅视图，不影响 AI 任务；可从窗口标签或窗口总览重新打开）",
  controlsAria: "窗口控制（仅视图，不改变 AI 任务）",
  readOnlyPill: "只读观察",
  windowHiddenTitle: "窗口已收起",
  windowHiddenBody: "从窗口标签、运行或窗口总览重新打开",
  runPrefix: "运行",
  taskFallback: "当前任务",
  endedTag: "已结束",
  endedNote: "任务已结束；最后画面只读保留。",
  failureNote: "AI 将据此决定继续或中止任务；操作员无需在此页操作。",
  running: "运行中",
  waiting: "等待中",
  done: "完成",
  failed: "失败",
  completed: "已完成",
  aborted: "已中止",
  expired: "已过期",
  timedOutWord: "超时",
  signalled: "已终止",
  cancelled: "已取消",
  unknown: "未确认",
  failExit: (code: number) => `失败 · 退出码 ${code}`,
  failExitUnconfirmed: "失败 · 退出码未确认",
  failTimeout: "失败 · 超时",
  lastState: (state: string) => `最后状态 · ${state}`,
  lastKnown: "最后已知",
  started: "开始",
  firstOutput: "首行输出",
  output: "已输出",
  passed: "已通过",
  exitCode: "退出码",
  exitedAt: "退出于",
  elapsed: "耗时",
  stoppedAt: "计时停于",
  notExited: "尚未退出",
  exitUnconfirmed: "未确认",
  actionRun: "AI 正在执行：",
  actionWait: "AI 正在等待：",
  streaming: "输出持续写入",
  waitingResponse: "等待响应",
  termHeadAuto: "流式输出 · 自动贴底",
  termHead: "流式输出",
  termRight: "stdout · stderr",
  atBottom: "已贴底",
  notAtBottom: "未贴底",
  backToLatest: (n: number) => `回到最新 · ${n} 行`,
  tailWaiting: "等待最新输出",
  tailNone: "无观察尾部（Runs 只保留运行元数据）",
  tailTruncated: "观察尾部已按 80 行 / 16 KiB 截断",
  tailAria: "流式输出，只读观察",
  lastFrameTag: (clock: string) => `最后画面 · 非实时 · ${clock}`,
  tailFootNote: "最近 80 行 / 16 KiB；Runs 只保留运行元数据",
  runsMetaOnly: "Runs 只保留运行元数据",
  runsLink: "在 Runs 中查看记录",
  disconnectTitle: "实时连接中断 · 正在重连",
  disconnectUpdated: (clock: string, age: string) => `最后更新 ${clock} · 已 ${age} 未更新`,
  disconnectWaiting: "等待重连 · 尚无最后更新时间",
  disconnectLastKnown: (n: number) => `最后已知 ${n} 个任务运行中`,
  disconnectAuto: "自动重连 · 无需操作",
  disconnectFoot: "最后画面取自断线前最后一条实时事件，只读保留；连上后自动回到实时",
  viewHistoryRuns: "查看历史运行记录",
  live: "直播中",
  lastEvent: (age: string) => `最近事件 ${age} 前`,
  outputAdded: (n: number) => `输出新增 ${n} 行`,
  dataStale: (age: string, clock: string) => `数据 ${age} 未更新（最后更新 ${clock}）`,
  disconnectedData: (age: string) => `连接中断 · 数据 ${age} 未更新`,
  disconnectedWaiting: "连接中断 · 等待重连",
  endedCaption: (age: string) => `已结束 · 最近事件 ${age} 前`,
  endedCaptionNoEvent: "已结束",
  liveStrip: "直播条",
  otherTasks: (n: number) => `其他 ${n} 个任务`,
  liveStripAria: (n: number) => `直播条：其他 ${n} 个任务`,
  liveCardAria: (name: string, action: string, state: string, timer: string) =>
    `切换到主舞台并固定：${name}，${action}，${state} ${timer}`,
  liveLatest: "最新输出",
  liveWaiting: "等待最新输出",
  liveNoCall: "等待调用",
  hasFailure: "含失败",
  liveFoot: "点击任务切换并固定 · 恢复跟随在舞台栏",
  liveAll: (n: number) => `+${n} · 查看全部`,
  liveAllTitle: "全部运行中任务",
  liveAllSub: "点击任务切换并固定",
  filmTitle: "执行记录",
  filmTotal: (n: number) => `${n} 次运行`,
  filmSub: "当前任务的执行胶片",
  filmFoot: "点按胶片项可在主窗口回看",
  filmReview: (ordinal: number, command: string, state: string, meta: string) =>
    `回看运行 #${ordinal}，${command}，${state}，${meta}`,
  filmRunning: "运行中",
  filmWaitingExit: "等待退出",
  filmExit: (code: number) => `退出 ${code}`,
  filmPassed: (n: number) => `${n} 通过`,
  filmLines: (n: number) => `${n} 行`,
  idleTitle: "当前没有 AI 任务",
  idleWait: "等待 AI 操作",
  idleNote: "AI 全自动执行 · 操作员只读观察",
  accessK: "接入与策略",
  accessV: "查看接入方式",
  accessAria: "查看接入方式（接入与策略页）",
  idleRemote: "只读观察 · 远程设备当前没有可显示的任务",
  idleDockLabel: "Dock · 本机工具",
  localTerminal: "本机 Terminal",
  localFiles: "本机 Files",
  localRuns: "本机 Runs",
  localScreen: "本机 Screen",
  localTerminalAria: "打开本机 Terminal",
  localFilesAria: "打开本机 Files",
  localRunsAria: "打开本机 Runs",
  localScreenAria: "打开本机 Screen（只读）",
  dockCurrentTask: "当前任务窗口",
  dockLocal: "本机工具",
  dockRun: "运行",
  dockRunAria: "运行（当前任务 Run 窗口）",
  dockBrowser: "Browser",
  dockBrowserAria: "Browser（只读观察）",
  dockTerminal: "Terminal",
  dockTerminalAria: "Terminal（只读观察）",
  dockMission: "窗口总览",
  dockMissionAria: "窗口总览（Mission Control）",
  failCardTitle: "运行失败",
  failNoDetail: "只读观察尾部没有可识别的错误行；以退出码为准。",
  failAssertion: "断言未通过",
  failActual: "实际停留",
  browserTitle: "浏览器会话",
  browserAria: "浏览器窗口（只读观察）",
  terminalSession: (n: number) => `终端会话 #${n}`,
  terminalAria: "终端窗口（只读观察）",
  obsBrowser: "只读观察 · 浏览器会话",
  obsTerminal: (n: number) => `只读观察 · 终端会话 #${n}`,
  obsNoInput: "只读观察 · 无输入",
  addrEmpty: "等待页面地址",
  remoteObserve: "只读观察 · 远程设备",
  heartbeat: "心跳",
  heartbeatNormal: "正常",
  heartbeatWaiting: "等待输出",
  linesReceived: (n: number) => `已收 ${n} 行`,
  noTaskTitle: "等待选择任务",
  noTaskBody: "点击直播条中的任务查看",
  listSep: "，"
};

type DesktopCopy = typeof desktopCopyZh;

const desktopCopyEn: DesktopCopy = {
  operating: "Operation display",
  subMulti: "Multi-task · main stage shows the active task",
  subSingle: "Single task · main stage shows the running task",
  subIdle: "Idle · waiting for an AI task",
  subEnded: "Ended · last frame kept",
  subNoTask: "Waiting for a task selection",
  followAi: "Follow AI",
  followOn: "On",
  pinned: (task: string) => (task === "" ? "Pinned" : `Pinned · ${task}`),
  followOnAria: "Follow AI: on; click to pin the current task",
  followOffAria: (task: string) => `Pinned: ${task}; resume following`,
  resumeFollow: "Resume follow",
  localTools: "Local tools",
  localToolsAria: "Open local tools (Terminal / Files / Runs / read-only Screen)",
  fullscreenAria: "Fullscreen (view only; does not affect the AI task)",
  exitFullscreenAria: "Exit fullscreen (view only; does not affect the AI task)",
  tabsLabel: "Current task window tabs",
  run: "Run",
  browser: "Browser",
  terminal: "Terminal",
  windowOverview: "Window overview",
  overviewNote: "View-only switch; does not affect the AI task",
  overviewShown: "Shown",
  overviewHidden: "Hidden",
  overviewClose: "Close window overview",
  close: "Close",
  minimizeAria: "Minimize window (view only; does not affect the AI task)",
  maximizeAria: "Maximize window (view only; does not affect the AI task)",
  restoreAria: "Restore window (view only; does not affect the AI task)",
  closeAria: "Close window (view only; does not affect the AI task; reopen from the window tabs or Window overview)",
  controlsAria: "Window controls (view only; do not change the AI task)",
  readOnlyPill: "Read-only",
  windowHiddenTitle: "Window collapsed",
  windowHiddenBody: "Reopen from the window tabs, Run, or Window overview",
  runPrefix: "Run",
  taskFallback: "Current task",
  endedTag: "Ended",
  endedNote: "The task ended; the last frame is kept read-only.",
  failureNote: "The AI decides whether to continue or stop from this; no operator action is needed here.",
  running: "Running",
  waiting: "Waiting",
  done: "Done",
  failed: "Failed",
  completed: "Completed",
  aborted: "Aborted",
  expired: "Expired",
  timedOutWord: "Timed out",
  signalled: "Signalled",
  cancelled: "Cancelled",
  unknown: "Unconfirmed",
  failExit: (code: number) => `Failed · exit ${code}`,
  failExitUnconfirmed: "Failed · exit unconfirmed",
  failTimeout: "Failed · timed out",
  lastState: (state: string) => `Last state · ${state}`,
  lastKnown: "Last known",
  started: "Started",
  firstOutput: "First output",
  output: "Output",
  passed: "Passed",
  exitCode: "Exit code",
  exitedAt: "Exited at",
  elapsed: "Duration",
  stoppedAt: "Timer stopped at",
  notExited: "not exited yet",
  exitUnconfirmed: "unconfirmed",
  actionRun: "AI is running: ",
  actionWait: "AI is waiting: ",
  streaming: "Output streaming",
  waitingResponse: "Waiting for response",
  termHeadAuto: "Streaming output · auto-follow",
  termHead: "Streaming output",
  termRight: "stdout · stderr",
  atBottom: "At bottom",
  notAtBottom: "Not at bottom",
  backToLatest: (n: number) => `Back to latest · ${n} lines`,
  tailWaiting: "Waiting for latest output",
  tailNone: "No observed tail (Runs keeps run metadata only)",
  tailTruncated: "The observed tail is bounded to 80 lines / 16 KiB",
  tailAria: "Streaming output, read-only",
  lastFrameTag: (clock: string) => `Last frame · not live · ${clock}`,
  tailFootNote: "Latest 80 lines / 16 KiB; Runs keeps run metadata only",
  runsMetaOnly: "Runs keeps run metadata only",
  runsLink: "View record in Runs",
  disconnectTitle: "Live connection lost · reconnecting",
  disconnectUpdated: (clock: string, age: string) => `Last update ${clock} · ${age} since last update`,
  disconnectWaiting: "Reconnecting · no last update time yet",
  disconnectLastKnown: (n: number) =>
    `Last known: ${n} running ${n === 1 ? "task" : "tasks"}`,
  disconnectAuto: "Auto-reconnect · no action needed",
  disconnectFoot: "The last frame is from the final live event before the disconnect and is kept read-only; live resumes after reconnect",
  viewHistoryRuns: "View historical run records",
  live: "Live",
  lastEvent: (age: string) => `Last event ${age} ago`,
  outputAdded: (n: number) => `${n} new output ${n === 1 ? "line" : "lines"}`,
  dataStale: (age: string, clock: string) => `Data ${age} stale (last update ${clock})`,
  disconnectedData: (age: string) => `Disconnected · data ${age} stale`,
  disconnectedWaiting: "Disconnected · reconnecting",
  endedCaption: (age: string) => `Ended · last event ${age} ago`,
  endedCaptionNoEvent: "Ended",
  liveStrip: "Live strip",
  otherTasks: (n: number) => `${n} other ${n === 1 ? "task" : "tasks"}`,
  liveStripAria: (n: number) => `Live strip: ${n} other ${n === 1 ? "task" : "tasks"}`,
  liveCardAria: (name: string, action: string, state: string, timer: string) =>
    `Switch to the main stage and pin: ${name}, ${action}, ${state} ${timer}`,
  liveLatest: "Latest output",
  liveWaiting: "Waiting for latest output",
  liveNoCall: "Waiting for a call",
  hasFailure: "Has failures",
  liveFoot: "Click a task to switch and pin · resume follow in the stage bar",
  liveAll: (n: number) => `+${n} · View all`,
  liveAllTitle: "All running tasks",
  liveAllSub: "Click a task to switch and pin",
  filmTitle: "Run history",
  filmTotal: (n: number) => `${n} ${n === 1 ? "run" : "runs"}`,
  filmSub: "The current task's execution film",
  filmFoot: "Click a film item to review it in the main window",
  filmReview: (ordinal: number, command: string, state: string, meta: string) =>
    `Review run #${ordinal}, ${command}, ${state}, ${meta}`,
  filmRunning: "Running",
  filmWaitingExit: "Waiting for exit",
  filmExit: (code: number) => `exit ${code}`,
  filmPassed: (n: number) => `${n} passed`,
  filmLines: (n: number) => `${n} lines`,
  idleTitle: "No AI task",
  idleWait: "Waiting for AI operations",
  idleNote: "AI runs automatically · operator observes read-only",
  accessK: "Access & policy",
  accessV: "View access",
  accessAria: "View how to connect (Access & policy page)",
  idleRemote: "Read-only · the remote device has no task to display right now",
  idleDockLabel: "Dock · Local tools",
  localTerminal: "Local Terminal",
  localFiles: "Local Files",
  localRuns: "Local Runs",
  localScreen: "Local Screen",
  localTerminalAria: "Open local Terminal",
  localFilesAria: "Open local Files",
  localRunsAria: "Open local Runs",
  localScreenAria: "Open local Screen (read-only)",
  dockCurrentTask: "Current task windows",
  dockLocal: "Local tools",
  dockRun: "Run",
  dockRunAria: "Run (current task's Run window)",
  dockBrowser: "Browser",
  dockBrowserAria: "Browser (read-only observation)",
  dockTerminal: "Terminal",
  dockTerminalAria: "Terminal (read-only observation)",
  dockMission: "Window overview",
  dockMissionAria: "Window overview (Mission Control)",
  failCardTitle: "Run failed",
  failNoDetail: "No recognisable error line in the observed tail; the exit code is the record.",
  failAssertion: "Assertion failed",
  failActual: "Stopped at",
  browserTitle: "Browser session",
  browserAria: "Browser window (read-only observation)",
  terminalSession: (n: number) => `Terminal session #${n}`,
  terminalAria: "Terminal window (read-only observation)",
  obsBrowser: "Read-only observation · Browser session",
  obsTerminal: (n: number) => `Read-only observation · Terminal session #${n}`,
  obsNoInput: "Read-only · no input",
  addrEmpty: "Waiting for a page address",
  remoteObserve: "Read-only · remote device",
  heartbeat: "Heartbeat",
  heartbeatNormal: "Normal",
  heartbeatWaiting: "Waiting for output",
  linesReceived: (n: number) => `${n} lines received`,
  noTaskTitle: "Waiting for a task selection",
  noTaskBody: "Pick a task from the live strip to view it",
  listSep: ", "
};

const desktopCopy: Record<Locale, DesktopCopy> = { zh: desktopCopyZh, en: desktopCopyEn };

// ── Pure display helpers (exported for tests) ───────────────────────────────────────────────

const ANSI_RE = /\u001b(?:\[[0-?]*[ -/]*[@-~]|\][^\u0007\u001b]*(?:\u0007|\u001b\\)|[@-Z\\-_])/g;

export function desktopStageStripAnsi(text: string): string {
  return text.replace(ANSI_RE, "");
}

function utf8Length(text: string): number {
  let count = 0;
  for (let index = 0; index < text.length; index += 1) {
    const code = text.charCodeAt(index);
    if (code < 0x80) count += 1;
    else if (code < 0x800) count += 2;
    else if (code >= 0xd800 && code <= 0xdbff) {
      count += 4;
      index += 1;
    } else count += 3;
  }
  return count;
}

/**
 * Bound observed output for display exactly like the observation caps: at most 80 lines and
 * 16 KiB, keeping the newest end. Never invents lines; an empty string yields no lines.
 */
export function desktopStageTailLines(text: string, maxLines = 80, maxBytes = 16_384): string[] {
  const clean = desktopStageStripAnsi(text).replace(/\r\n?/g, "\n");
  if (clean === "") return [];
  const lines = clean.split("\n");
  while (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  let start = Math.max(0, lines.length - maxLines);
  let out = lines.slice(start);
  let total = out.reduce((sum, line) => sum + utf8Length(line) + 1, 0);
  while (total > maxBytes && out.length > 1) {
    total -= utf8Length(out[0]!) + 1;
    out = out.slice(1);
    start += 1;
  }
  if (out.length === 1 && total > maxBytes) {
    let line = out[0]!;
    while (utf8Length(line) > maxBytes && line.length > 0) {
      line = line.slice(Math.ceil(line.length / 8));
    }
    out = [line];
  }
  return out;
}

export type DesktopFailureSummary = {
  /** The first error/assertion line from the observed tail (never a synthesized sentence). */
  title: string;
  assertion: string | null;
  actual: string | null;
};

const ERROR_LINE_RE = /\b(?:Error|AssertionError|TypeError|ReferenceError|RangeError|TimeoutError|SyntaxError)\b/;

/**
 * Reduced failure summary from the current observation tail: an error line, an assertion line
 * and an actual value when the output states one (`got …` / `received …` / `actual …`). Returns
 * null when the tail has nothing recognisable — the caller then says so instead of guessing.
 */
export function desktopFailureSummary(text: string): DesktopFailureSummary | null {
  const lines = desktopStageTailLines(text)
    .map((line) => line.trim())
    .filter((line) => line !== "");
  if (lines.length === 0) return null;
  const assertion = lines.find((line) => /\bexpect\s*\(/.test(line)) ?? null;
  const errorLine = lines.find((line) => ERROR_LINE_RE.test(line)) ?? null;
  const failedLine = [...lines].reverse().find((line) => /^[✗✘×]/.test(line)) ?? null;
  const raw = desktopStageStripAnsi(text);
  const patterns: readonly RegExp[] = [
    /\bgot\s+([^\s,;"']+)/i,
    /\breceived\s*[:=]?\s*([^\s,;"']+)/i,
    /\bactual\s*[:=]?\s*([^\s,;"']+)/i,
    /\bExpected\b[^,\n]*\bto\s+(?:be|equal)\s+([^\s,;"']+)/i
  ];
  let actual: string | null = null;
  for (const pattern of patterns) {
    const match = raw.match(pattern);
    if (match?.[1] !== undefined && match[1] !== "") {
      actual = match[1].replace(/[.)\]]+$/, "");
      break;
    }
  }
  const title = errorLine ?? assertion ?? failedLine;
  if (title === null && actual === null) return null;
  return { title: title ?? lines[lines.length - 1]!, assertion, actual };
}

/** `MM:SS` elapsed text for a duration; `—` when unknown. */
function fmtDuration(ms: number | null): string {
  if (ms === null || !Number.isFinite(ms) || ms < 0) return "—";
  if (ms < 1000) return ms < 100 ? `${Math.max(0, Math.round(ms))}ms` : `${(ms / 1000).toFixed(1)}s`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`;
  const total = Math.floor(ms / 1000);
  return `${Math.floor(total / 60)}m ${String(total % 60).padStart(2, "0")}s`;
}

/** Compact age text: `0.2s`, `12s`, `1m 05s`. */
function fmtAge(ms: number): string {
  const value = Number.isFinite(ms) ? Math.max(0, ms) : 0;
  if (value < 10_000) return `${(value / 1000).toFixed(1)}s`;
  if (value < 60_000) return `${Math.floor(value / 1000)}s`;
  const total = Math.floor(value / 1000);
  return `${Math.floor(total / 60)}m ${String(total % 60).padStart(2, "0")}s`;
}

function wordLabel(word: string, T: DesktopCopy): string {
  switch (word) {
    case "succeeded":
    case "done":
    case "complete":
    case "completed":
    case "ok":
      return T.done;
    case "failed":
    case "failure":
    case "error":
      return T.failed;
    case "timed_out":
    case "timeout":
      return T.timedOutWord;
    case "signalled":
      return T.signalled;
    case "cancelled":
    case "canceled":
      return T.cancelled;
    case "running":
    case "open":
    case "started":
    case "in_progress":
      return T.running;
    case "waiting":
    case "pending":
    case "accepted":
      return T.waiting;
    case "unknown":
      return T.unknown;
    default:
      return "";
  }
}

function taskStateLabel(state: AiTaskState, T: DesktopCopy): string {
  if (state === "completed") return T.completed;
  if (state === "aborted") return T.aborted;
  if (state === "expired") return T.expired;
  return T.running;
}

function failureLabel(facts: DesktopRunFacts | null, T: DesktopCopy): string {
  if (facts !== null && facts.timedOut) return T.failTimeout;
  if (facts !== null && facts.exitCode !== null) return T.failExit(facts.exitCode);
  return T.failExitUnconfirmed;
}

function trapTab(event: ReactKeyboardEvent<HTMLElement>, root: HTMLElement | null): void {
  if (event.key !== "Tab" || root === null) return;
  const focusables = Array.from(
    root.querySelectorAll<HTMLElement>(
      'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
    )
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
}

// ── Small icons (decorative; every control has a text/aria label) ───────────────────────────

type IconProps = { size?: number };

function Svg(props: { size?: number; children: ReactNode; viewBox?: string; strokeWidth?: number; fill?: string }) {
  const size = props.size ?? 14;
  return (
    <svg
      width={size}
      height={size}
      viewBox={props.viewBox ?? "0 0 24 24"}
      fill={props.fill ?? "none"}
      stroke={props.fill !== undefined ? "none" : "currentColor"}
      strokeWidth={props.strokeWidth ?? 1.9}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {props.children}
    </svg>
  );
}

function IconTerminal({ size }: IconProps) {
  return (
    <Svg size={size} strokeWidth={2.1}>
      <path d="m5 7.5 4.6 4.5L5 16.5M12.5 16.5H19" />
    </Svg>
  );
}
function IconRun({ size }: IconProps) {
  return (
    <Svg size={size} fill="currentColor" viewBox="0 0 24 24">
      <path d="M8 5.5v13l11-6.5-11-6.5Z" />
    </Svg>
  );
}
function IconBrowser({ size }: IconProps) {
  return (
    <Svg size={size} strokeWidth={1.8}>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M3.5 12h17M12 3.5c2.6 2.4 3.9 5.2 3.9 8.5s-1.3 6.1-3.9 8.5c-2.6-2.4-3.9-5.2-3.9-8.5S9.4 5.9 12 3.5Z" />
    </Svg>
  );
}
function IconEye({ size }: IconProps) {
  return (
    <Svg size={size ?? 12} strokeWidth={1.9}>
      <path d="M2.5 12S6 5.6 12 5.6 21.5 12 21.5 12 18 18.4 12 18.4 2.5 12 2.5 12Z" />
      <circle cx="12" cy="12" r="2.6" />
    </Svg>
  );
}
function IconMin({ size }: IconProps) {
  return (
    <Svg size={size ?? 12} strokeWidth={2.5}>
      <path d="M5 12h14" />
    </Svg>
  );
}
function IconMax({ size }: IconProps) {
  return (
    <Svg size={size ?? 11} strokeWidth={2.1}>
      <rect x="5.5" y="5.5" width="13" height="13" rx="1.6" />
    </Svg>
  );
}
function IconRestore({ size }: IconProps) {
  return (
    <Svg size={size ?? 12} strokeWidth={1.9}>
      <rect x="4" y="8" width="12" height="12" rx="1.6" />
      <path d="M8 8V5.5A1.5 1.5 0 0 1 9.5 4h9A1.5 1.5 0 0 1 20 5.5v9a1.5 1.5 0 0 1-1.5 1.5H16" />
    </Svg>
  );
}
function IconX({ size }: IconProps) {
  return (
    <Svg size={size ?? 12} strokeWidth={2.5}>
      <path d="m6 6 12 12M18 6 6 18" />
    </Svg>
  );
}
function IconCheck({ size }: IconProps) {
  return (
    <Svg size={size ?? 11} strokeWidth={3}>
      <path d="m5 12.5 4.5 4.5L19 7" />
    </Svg>
  );
}
function IconArrow({ size }: IconProps) {
  return (
    <Svg size={size ?? 11} strokeWidth={2.4}>
      <path d="M5 12h14m-5-5 5 5-5 5" />
    </Svg>
  );
}
function IconReconnect({ size }: IconProps) {
  return (
    <Svg size={size ?? 14} strokeWidth={1.9}>
      <path d="M20 11a8 8 0 0 0-14.3-4.4M4 4v4h4M4 13a8 8 0 0 0 14.3 4.4M20 20v-4h-4" />
    </Svg>
  );
}
function IconOverview({ size }: IconProps) {
  return (
    <Svg size={size ?? 14} strokeWidth={1.9}>
      <rect x="3.5" y="4.5" width="7.2" height="6.2" rx="1.6" />
      <rect x="13.3" y="4.5" width="7.2" height="6.2" rx="1.6" />
      <rect x="3.5" y="13.3" width="7.2" height="6.2" rx="1.6" />
      <rect x="13.3" y="13.3" width="7.2" height="6.2" rx="1.6" />
    </Svg>
  );
}
function IconLocalTools({ size }: IconProps) {
  return (
    <Svg size={size ?? 14} strokeWidth={1.9}>
      <rect x="3" y="4" width="18" height="16" rx="2.5" />
      <path d="M7 9l3 3-3 3M13 15h4" />
    </Svg>
  );
}
function IconExpand({ size }: IconProps) {
  return (
    <Svg size={size ?? 15} strokeWidth={2}>
      <path d="M9 4H4v5M15 4h5v5M9 20H4v-5M15 20h5v-5" />
    </Svg>
  );
}
function IconShrink({ size }: IconProps) {
  return (
    <Svg size={size ?? 15} strokeWidth={2}>
      <path d="M4 9h5V4M20 9h-5V4M4 15h5v5M20 15h-5v5" />
    </Svg>
  );
}
function IconDown({ size }: IconProps) {
  return (
    <Svg size={size ?? 9} strokeWidth={2.6}>
      <path d="M12 5v14m-6-6 6 6 6-6" />
    </Svg>
  );
}
function IconLock({ size }: IconProps) {
  return (
    <Svg size={size ?? 11} strokeWidth={1.9}>
      <rect x="5" y="10.5" width="14" height="10" rx="2.2" />
      <path d="M8 10.5V7.8a4 4 0 0 1 8 0v2.7" />
    </Svg>
  );
}
function IconClock({ size }: IconProps) {
  return (
    <Svg size={size ?? 11} strokeWidth={1.9}>
      <circle cx="12" cy="12" r="8" />
      <path d="M12 7.5V12l3 2" />
    </Svg>
  );
}
function IconFiles({ size }: IconProps) {
  return (
    <Svg size={size ?? 16} strokeWidth={1.8}>
      <path d="M3.5 7.2A2 2 0 0 1 5.5 5.2h4l1.7 1.8h7.3a2 2 0 0 1 2 2v7.8a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2V7.2Z" />
    </Svg>
  );
}
function IconRunsList({ size }: IconProps) {
  return (
    <Svg size={size ?? 16} strokeWidth={1.8}>
      <path d="M8 6h12M8 12h12M8 18h12M4 6h.01M4 12h.01M4 18h.01" />
    </Svg>
  );
}
function IconScreen({ size }: IconProps) {
  return (
    <Svg size={size ?? 16} strokeWidth={1.8}>
      <rect x="3" y="4.5" width="18" height="12" rx="2" />
      <path d="M9 20h6M12 16.5V20" />
    </Svg>
  );
}
function windowIcon(kind: AiWindowKind, size?: number): ReactNode {
  if (kind === "browser") return <IconBrowser size={size ?? 13} />;
  return <IconTerminal size={size ?? 13} />;
}

/** Honest placeholder for an observation window with no drawable frame (no retry control). */
function ObservationPlaceholder(props: { title: string; note: string }) {
  return (
    <div className="dx-obs-ph">
      <span className="dx-obs-ph-mark" aria-hidden="true">
        <IconEye size={18} />
      </span>
      <b className="dx-obs-ph-title">{props.title}</b>
      <span className="dx-obs-ph-note">{props.note}</span>
    </div>
  );
}

// ── Component ───────────────────────────────────────────────────────────────────────────────

export function DDesktopStage(props: DDesktopProps) {
  const [locale] = useLocale();
  const T = desktopCopy[locale];
  const { task, view, observation: liveObservation, nowMs, remote } = props;
  const taskId = task?.id ?? null;
  const listSep = T.listSep;

  // ── Task sets and connection truth ────────────────────────────────────────────────────────
  const running = useMemo(() => {
    const list = desktopRunningTasks(props.allTasks);
    if (task !== null && (task.state === "running" || task.state === "handed_over") && !list.some((entry) => entry.id === task.id)) {
      return [task, ...list];
    }
    return list;
  }, [props.allTasks, task]);
  const taskRunning = task !== null && (task.state === "running" || task.state === "handed_over");
  const hasRunning = running.length > 0;
  const idle = !hasRunning && task === null;
  const ended = !hasRunning && task !== null;
  const disconnect = !props.feedLive && props.tasksState !== "connecting";
  // Disconnect keeps the last-known picture: snapshot the observation frames and bounded live
  // tails at the moment the event feed drops, so a late frame can never creep into the frozen
  // stage. Reconnect clears the snapshots and live data resumes.
  const frozenObservationRef = useRef<ObserveState | null>(null);
  const frozenTailsRef = useRef<TaskTails | null>(null);
  if (disconnect) {
    if (frozenObservationRef.current === null) frozenObservationRef.current = liveObservation;
    if (frozenTailsRef.current === null) frozenTailsRef.current = props.tails;
  } else {
    frozenObservationRef.current = null;
    frozenTailsRef.current = null;
  }
  const observation = disconnect ? frozenObservationRef.current ?? liveObservation : liveObservation;
  const tails = disconnect ? frozenTailsRef.current ?? props.tails : props.tails;

  const summaries = useMemo(
    () => desktopTaskSummaries(props.allTasks, tails, nowMs),
    [props.allTasks, tails, nowMs]
  );
  const summaryById = useMemo(() => new Map(summaries.map((summary) => [summary.task.id, summary])), [summaries]);
  const selectedSummary = useMemo(
    () => (task === null ? null : summaryById.get(task.id) ?? desktopSelectedSummary(task, null, nowMs)),
    [task, summaryById, nowMs]
  );
  const otherSummaries = useMemo(() => {
    const result: DesktopTaskSummary[] = [];
    for (const entry of running) {
      if (entry.id === taskId) continue;
      const summary =
        summaryById.get(entry.id) ??
        desktopSelectedSummary(entry, tails.byTask[entry.id] ?? null, nowMs);
      if (summary !== null) result.push(summary);
    }
    return result;
  }, [running, taskId, summaryById, tails, nowMs]);
  const visibleSummaries = otherSummaries.slice(0, 3);
  const hiddenCount = Math.max(0, otherSummaries.length - visibleSummaries.length);
  const showLive = otherSummaries.length > 0 && (running.length >= 2 || task === null || !taskRunning);

  // ── Window / view state (view-only; never writes to the task) ─────────────────────────────
  const [closed, setClosed] = useState<Set<AiWindowKind>>(() => new Set());
  const [minimized, setMinimized] = useState<Set<AiWindowKind>>(() => new Set());
  const [maximized, setMaximized] = useState(false);
  const [runPick, setRunPick] = useState<string | null>(null);
  const [overflowOpen, setOverflowOpen] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  const [records, setRecords] = useState<Record<string, RunRecord>>({});
  const overviewRef = useRef<HTMLDivElement | null>(null);
  const overviewOpenerRef = useRef<HTMLElement | null>(null);
  const overflowRef = useRef<HTMLDivElement | null>(null);
  const overflowOpenerRef = useRef<HTMLElement | null>(null);
  const overflowBtnRef = useRef<HTMLButtonElement | null>(null);
  const handledOpenRequest = useRef(0);
  const recordsRequested = useRef<Map<string, string>>(new Map());
  const recordsFailed = useRef<Map<string, string>>(new Map());
  const frozenRef = useRef<number | null>(null);
  const frozenLastUpdateRef = useRef<number | null | undefined>(undefined);
  const tailRef = useRef<HTMLDivElement | null>(null);
  const stuckRef = useRef(true);
  const prevTailRef = useRef<{ key: string; count: number }>({ key: "", count: 0 });
  const [stuck, setStuck] = useState(true);
  const [newSinceStuck, setNewSinceStuck] = useState(0);
  const [addedLines, setAddedLines] = useState(0);
  const [beats, setBeats] = useState<number[]>([]);
  const lastBeatRef = useRef<number | null>(null);

  // ── Derived observation / run data ────────────────────────────────────────────────────────
  const observedKinds = useMemo(() => {
    const found = new Set<AiWindowKind>();
    const add = (kind: string) => {
      if (kind === "browser" || kind === "browser_session") found.add("browser");
      else if (kind === "terminal") found.add("terminal");
      else if (kind === "run" || kind === "runs") found.add("runs");
    };
    if (observation.ready !== null) for (const session of observation.ready.sessions) add(session.kind);
    for (const frame of Object.values(observation.frames)) add(frame.kind);
    return found;
  }, [observation]);

  // Task windows: Run is always present; Browser/Terminal only when the task actually used them.
  const taskWindows: AiWindowKind[] = task === null
    ? []
    : [
        "runs",
        ...(props.windowTabs.includes("browser") || observedKinds.has("browser") ? (["browser"] as AiWindowKind[]) : []),
        ...(props.windowTabs.includes("terminal") || observedKinds.has("terminal") ? (["terminal"] as AiWindowKind[]) : [])
      ];
  const taskWindowsRef = useRef<AiWindowKind[]>(taskWindows);
  taskWindowsRef.current = taskWindows;

  const runEntries = useMemo(
    () => (task !== null ? taskRunEntries(task, observation) : []),
    [task, observation]
  );
  const selectedEntry = useMemo(() => {
    if (runEntries.length === 0) return null;
    return runEntries.find((entry) => entry.key === runPick) ?? defaultTaskRun(runEntries);
  }, [runEntries, runPick]);
  const selectedRecord = selectedEntry?.runId != null ? records[selectedEntry.runId] : undefined;

  // One last-known reference shared with the sidebar: the latest observation frame/update, else
  // the task's own activity. Disconnect freezes the banner, timer and caption on this same value
  // so `最后更新`, `计时停于` and `最后画面` cannot disagree by a second.
  const lastUpdateAt = observation.updatedAtMs ?? task?.updatedAtMs ?? task?.lastActivityMs ?? 0;
  const lastUpdateMs = lastUpdateAt > 0 ? lastUpdateAt : null;

  const currentCall: AiCallView | null =
    selectedSummary?.activeCall ?? (view !== null ? view.cards.find((call) => call.state === "running") ?? view.cards.find((call) => call.state === "waiting") ?? null : null);
  const activeCall: AiCallView | null =
    currentCall !== null && (currentCall.state === "running" || currentCall.state === "waiting") ? currentCall : null;

  const staleData =
    !disconnect &&
    props.feedLive &&
    hasRunning &&
    observation.phase === "live" &&
    activeCall !== null &&
    lastUpdateMs !== null &&
    nowMs - lastUpdateMs >= 10_000;
  const frozen = disconnect || staleData;
  if (frozen) {
    if (frozenRef.current === null) frozenRef.current = nowMs;
    if (frozenLastUpdateRef.current === undefined) frozenLastUpdateRef.current = lastUpdateMs;
  } else {
    frozenRef.current = null;
    frozenLastUpdateRef.current = undefined;
  }
  const timerNow = frozen ? frozenRef.current ?? nowMs : nowMs;
  // Frozen displays (elapsed timer, last-frame clock) keep the last-known value, never a late
  // observation frame's timestamp.
  const shownLastUpdateMs = frozen ? frozenLastUpdateRef.current ?? lastUpdateMs : lastUpdateMs;

  const runFacts = useMemo(
    () =>
      selectedEntry !== null
        ? desktopRunFacts({ entry: selectedEntry, record: selectedRecord, nowMs: timerNow, remote })
        : null,
    [selectedEntry, selectedRecord, timerNow, remote]
  );
  const runFailed = runFacts !== null && runFacts.failed === true;

  // Run state word for the header / facts (never calls a missing exit code failed).
  const runStateWord = (() => {
    if (runFacts === null) return "";
    if (runFacts.failed) return "failed";
    if (runFacts.running) return "running";
    if (runFacts.exitCode !== null) return runFacts.exitCode === 0 ? "succeeded" : "failed";
    const state = runFacts.stateWord;
    if (state === "succeeded" || state === "done" || state === "completed" || state === "complete" || state === "ok") return "succeeded";
    if (state === "running" || state === "open" || state === "started" || state === "in_progress") {
      return selectedEntry?.callState === "done" || selectedEntry?.callState === "failed" ? "succeeded" : state;
    }
    if (state !== "") return state;
    if (selectedEntry?.callState === "done") return "succeeded";
    if (selectedEntry?.callState === "cancelled") return "cancelled";
    return "unknown";
  })();
  const liveRun = !ended && !frozen && runFacts !== null && runFacts.running === true;
  // The task call's own start is the run's start as the task reported it; the Runs record's
  // start/duration remain the fallback for a record-only run.
  const startedMs = selectedEntry?.startedAtMs ?? runFacts?.startedAtMs ?? null;
  const durationMs = runFacts?.durationMs ?? selectedEntry?.call?.ms ?? null;
  const endedAtMs =
    startedMs !== null && durationMs !== null
      ? startedMs + durationMs
      : selectedEntry?.call?.endedAtMs ?? task?.endedAtMs ?? null;
  const frozenElapsedMs = startedMs !== null ? Math.max(0, (shownLastUpdateMs ?? timerNow) - startedMs) : null;

  const tailText = runFacts?.outputText ?? "";
  const tailLines = useMemo(() => desktopStageTailLines(tailText), [tailText]);
  const failureSummary = useMemo(
    () => (selectedEntry !== null && runFailed ? desktopFailureSummary(tailText) : null),
    [selectedEntry, runFailed, tailText]
  );

  // ── Active main window ────────────────────────────────────────────────────────────────────
  const focused = props.focusedWindow;
  const activeWindow: AiWindowKind =
    task === null
      ? "runs"
      : focused !== "files" && focused !== "screen" && taskWindows.includes(focused)
        ? focused
        : "runs";
  const activeHidden = task !== null && (closed.has(activeWindow) || minimized.has(activeWindow));
  const showFilm =
    task !== null &&
    !showLive &&
    !disconnect &&
    !(runFailed && activeWindow === "runs") &&
    runEntries.length > 0;
  const hasSide = (showLive || showFilm) && !maximized;

  const browserSuffix = task !== null && dBrowserAddress(task).host !== "" ? dBrowserTitle(task) : "";
  const browserPrimary = task !== null ? observePrimaryBrowser(observation) : null;
  const browserSlot =
    task !== null
      ? dFrameSlot({
          observation,
          sessionId: browserPrimary?.sessionId ?? null,
          endedReason: observation.endedReason,
          nowMs: timerNow,
          liveSinceMs: props.observeLiveSinceMs
        })
      : null;
  const terminalPrimary = task !== null ? observePrimaryTerminal(observation) : null;
  const terminalOrdinal = terminalPrimary?.ordinal ?? 1;
  const terminalSlot =
    task !== null
      ? dFrameSlot({
          observation,
          sessionId: terminalPrimary?.sessionId ?? null,
          endedReason: observation.endedReason,
          nowMs: timerNow,
          liveSinceMs: props.observeLiveSinceMs
        })
      : null;
  const terminalCommand = (() => {
    if (task === null) return null;
    const calls = task.calls.filter((call) => call.tool.startsWith("terminal."));
    for (let index = calls.length - 1; index >= 0; index -= 1) {
      const parsed = dTerminalCommand(calls[index]!.argsSummary);
      if (parsed.command !== "") return parsed.command;
    }
    return null;
  })();

  const entryOrdinal = selectedEntry?.ordinal ?? null;
  const taskTitle = task?.title?.trim() ?? "";
  const titleOfTask = taskTitle !== "" ? taskTitle : T.taskFallback;
  const windowTitleOf = (kind: AiWindowKind): string => {
    if (kind === "runs") {
      if (task === null) return T.runPrefix;
      return entryOrdinal !== null ? `${T.runPrefix} #${entryOrdinal} — ${titleOfTask}` : `${T.runPrefix} — ${titleOfTask}`;
    }
    if (kind === "browser") return browserSuffix !== "" ? `${T.browserTitle} — ${browserSuffix}` : T.browserTitle;
    if (kind === "terminal") {
      return terminalCommand !== null ? `${T.terminalSession(terminalOrdinal)} — ${terminalCommand}` : T.terminalSession(terminalOrdinal);
    }
    return "";
  };
  const windowLabelOf = (kind: AiWindowKind): string => {
    if (kind === "runs") return T.run;
    if (kind === "browser") return T.browser;
    return T.terminal;
  };

  // ── Effects: reset view state per task ────────────────────────────────────────────────────
  useEffect(() => {
    setClosed(new Set());
    setMinimized(new Set());
    setMaximized(false);
    setRunPick(null);
    setOverflowOpen(false);
    setBeats([]);
    lastBeatRef.current = null;
    prevTailRef.current = { key: "", count: 0 };
    stuckRef.current = true;
    setStuck(true);
    setNewSinceStuck(0);
    setAddedLines(0);
  }, [taskId]);

  // Window-open request from LocalApp ("View task run"): open/focus, never write.
  useEffect(() => {
    const request = props.openWindowRequest;
    if (request === null || request.nonce === handledOpenRequest.current) return;
    handledOpenRequest.current = request.nonce;
    const kind = request.window;
    if (task === null || (kind !== "runs" && kind !== "browser" && kind !== "terminal")) return;
    if (!taskWindowsRef.current.includes(kind)) return;
    setClosed((previous) => {
      if (!previous.has(kind)) return previous;
      const next = new Set(previous);
      next.delete(kind);
      return next;
    });
    setMinimized((previous) => {
      if (!previous.has(kind)) return previous;
      const next = new Set(previous);
      next.delete(kind);
      return next;
    });
    setMaximized(false);
    props.onFocusWindow(kind);
    // Only a new request or a new task should run this; the handlers are stable in LocalApp.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.openWindowRequest, taskId]);

  // Load run metadata (`runs.get`) for the task's executions; retry when a run's state changes.
  const runRecordsKey = runEntries
    .map((entry) => (entry.runId !== null ? `${entry.runId}:${entry.callState ?? ""}:${entry.stateWord}` : ""))
    .filter((part) => part !== "")
    .join("|");
  useEffect(() => {
    const loadRecord = props.loadRunRecord;
    if (remote || loadRecord === null || task === null) return;
    for (const entry of runEntries) {
      const runId = entry.runId;
      if (runId === null) continue;
      const stateKey = `${entry.callState ?? ""}:${entry.stateWord}`;
      if (recordsRequested.current.get(runId) === stateKey) continue;
      if (recordsFailed.current.get(runId) === stateKey) continue;
      recordsRequested.current.set(runId, stateKey);
      void loadRecord(runId)
        .then((record) => {
          setRecords((previous) => (previous[runId] !== undefined ? previous : { ...previous, [runId]: record }));
        })
        .catch(() => {
          recordsFailed.current.set(runId, stateKey);
        });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [runRecordsKey, remote, taskId, props.loadRunRecord]);

  // Tail autoscroll / new-line counters.
  const tailKey = task !== null && selectedEntry !== null ? `${task.id}:${selectedEntry.key}` : "";
  useEffect(() => {
    const previous = prevTailRef.current;
    const count = tailLines.length;
    const el = tailRef.current;
    if (previous.key !== tailKey) {
      prevTailRef.current = { key: tailKey, count };
      stuckRef.current = true;
      setStuck(true);
      setNewSinceStuck(0);
      setAddedLines(0);
      if (el !== null) el.scrollTop = el.scrollHeight;
      return;
    }
    if (count > previous.count) {
      const diff = count - previous.count;
      setAddedLines((value) => value + diff);
      if (!stuckRef.current) setNewSinceStuck((value) => value + diff);
    } else if (count < previous.count) {
      setAddedLines(0);
    }
    prevTailRef.current = { key: tailKey, count };
    if (stuckRef.current && el !== null) el.scrollTop = el.scrollHeight;
  }, [tailKey, tailLines.length, tailText]);

  // Observation beat timestamps (client-side arrival times; not a server heartbeat).
  useEffect(() => {
    if (disconnect || observation.phase !== "live" || observation.updatedAtMs === null) return;
    const at = observation.updatedAtMs;
    if (at === lastBeatRef.current) return;
    lastBeatRef.current = at;
    setBeats((previous) => [...previous.slice(-31), at]);
  }, [observation.updatedAtMs, observation.phase, disconnect]);

  // Focus handling for the in-stage `窗口总览` (Esc is owned by LocalApp).
  useEffect(() => {
    if (!props.missionOpen) return;
    overviewOpenerRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const root = overviewRef.current;
    const target = root?.querySelector<HTMLElement>("[data-lf-overview-card]") ?? root?.querySelector<HTMLElement>("button") ?? null;
    target?.focus();
    const opener = overviewOpenerRef.current;
    return () => {
      if (opener !== null && document.contains(opener)) opener.focus();
    };
  }, [props.missionOpen]);

  // Focus handling for `+N · 查看全部` (local dialog; owns Esc and stops it reaching LocalApp).
  useEffect(() => {
    if (!overflowOpen) return;
    const root = overflowRef.current;
    const target = root?.querySelector<HTMLElement>("[data-lf-live-overflow-item]") ?? root?.querySelector<HTMLElement>("button") ?? null;
    target?.focus();
    return () => {
      const opener = overflowOpenerRef.current ?? overflowBtnRef.current;
      overflowOpenerRef.current = null;
      if (opener !== null && document.contains(opener)) opener.focus();
    };
  }, [overflowOpen]);
  useEffect(() => {
    if (overflowOpen && otherSummaries.length === 0) setOverflowOpen(false);
  }, [overflowOpen, otherSummaries.length]);

  // ── Window actions (view-only) ────────────────────────────────────────────────────────────
  const openOrFocus = (kind: AiWindowKind): void => {
    if (kind !== "runs" && kind !== "browser" && kind !== "terminal") return;
    setClosed((previous) => {
      if (!previous.has(kind)) return previous;
      const next = new Set(previous);
      next.delete(kind);
      return next;
    });
    setMinimized((previous) => {
      if (!previous.has(kind)) return previous;
      const next = new Set(previous);
      next.delete(kind);
      return next;
    });
    if (maximized && activeWindow !== kind) setMaximized(false);
    props.onFocusWindow(kind);
  };
  const closeWindow = (kind: AiWindowKind): void => {
    if (maximized) setMaximized(false);
    setClosed((previous) => new Set(previous).add(kind));
    setMinimized((previous) => {
      if (!previous.has(kind)) return previous;
      const next = new Set(previous);
      next.delete(kind);
      return next;
    });
  };
  const minimizeWindow = (kind: AiWindowKind): void => {
    if (maximized) setMaximized(false);
    setMinimized((previous) => new Set(previous).add(kind));
  };
  const toggleMaximize = (kind: AiWindowKind): void => {
    if (activeWindow !== kind) {
      openOrFocus(kind);
      setMaximized(true);
      return;
    }
    setMaximized((value) => !value);
  };

  const toggleFollow = (): void => {
    if (disconnect) return; // frozen during a disconnect: never changes the task
    props.onToggleFollow();
  };

  const selectOther = (summary: DesktopTaskSummary): void => {
    setOverflowOpen(false);
    props.onSelectTask(summary.task.id);
  };

  const scrollTailToBottom = (): void => {
    const el = tailRef.current;
    if (el !== null) el.scrollTop = el.scrollHeight;
    stuckRef.current = true;
    setStuck(true);
    setNewSinceStuck(0);
  };
  const onTailScroll = (): void => {
    const el = tailRef.current;
    if (el === null) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    const atBottom = distance <= 24;
    if (atBottom !== stuckRef.current) {
      stuckRef.current = atBottom;
      setStuck(atBottom);
      if (atBottom) setNewSinceStuck(0);
    }
  };
  const onTailKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    if (event.key === "End") {
      event.preventDefault();
      scrollTailToBottom();
    }
  };

  const onOverflowKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      event.nativeEvent.stopImmediatePropagation?.();
      setOverflowOpen(false);
      return;
    }
    trapTab(event, overflowRef.current);
  };
  const onOverviewKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    trapTab(event, overviewRef.current);
  };

  const openOverflow = (): void => {
    overflowOpenerRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setOverflowOpen(true);
  };

  // ── Render helpers: shared status chips ───────────────────────────────────────────────────
  const renderRunStatus = (): ReactNode => {
    if (task === null) return null;
    if (runFailed) {
      const label = failureLabel(runFacts, T);
      if (frozen) {
        return (
          <span className="dx-win-status dx-win-status-muted" role="status">
            <span className="dx-dot dx-dot-hollow" aria-hidden="true" />
            {T.lastState(T.failed)}
          </span>
        );
      }
      return (
        <span className="dx-win-status dx-win-status-fail" role="status">
          <IconX size={11} />
          {label}
        </span>
      );
    }
    if (ended) {
      const label = taskStateLabel(task.state, T);
      if (task.state === "completed") {
        return (
          <span className="dx-win-status dx-win-status-ok" role="status">
            <IconCheck size={11} />
            {label}
          </span>
        );
      }
      return (
        <span className="dx-win-status dx-win-status-muted" role="status">
          <span className="dx-dot dx-dot-hollow" aria-hidden="true" />
          {label}
        </span>
      );
    }
    if (frozen) {
      return (
        <span className="dx-win-status dx-win-status-muted" role="status">
          <span className="dx-dot dx-dot-hollow" aria-hidden="true" />
          {T.lastState(wordLabel(runStateWord, T) || T.running)}
        </span>
      );
    }
    if (runStateWord === "running") {
      const elapsed = startedMs !== null ? Math.max(0, nowMs - startedMs) : null;
      return (
        <span className="dx-win-status dx-win-status-run" role="status">
          <span className="dx-dot dx-dot-ok" aria-hidden="true" />
          {wordLabel(runStateWord, T)}
          {elapsed !== null && <span className="dx-timer">{aiElapsedClock(elapsed)}</span>}
        </span>
      );
    }
    if (runStateWord === "failed" || runStateWord === "timed_out") {
      return (
        <span className="dx-win-status dx-win-status-fail" role="status">
          <IconX size={11} />
          {failureLabel(runFacts, T)}
        </span>
      );
    }
    const label = wordLabel(runStateWord, T);
    if (runStateWord === "succeeded") {
      return (
        <span className="dx-win-status dx-win-status-ok" role="status">
          <IconCheck size={11} />
          {T.done}
        </span>
      );
    }
    return (
      <span className="dx-win-status dx-win-status-muted" role="status">
        <span className="dx-dot dx-dot-hollow" aria-hidden="true" />
        {label !== "" ? label : T.unknown}
      </span>
    );
  };

  const renderObsStatus = (): ReactNode => {
    if (task === null) return null;
    if (ended) {
      if (task.state === "completed") {
        return (
          <span className="dx-win-status dx-win-status-ok" role="status">
            <IconCheck size={11} />
            {taskStateLabel(task.state, T)}
          </span>
        );
      }
      return (
        <span className="dx-win-status dx-win-status-muted" role="status">
          <span className="dx-dot dx-dot-hollow" aria-hidden="true" />
          {taskStateLabel(task.state, T)}
        </span>
      );
    }
    if (frozen) {
      return (
        <span className="dx-win-status dx-win-status-muted" role="status">
          <span className="dx-dot dx-dot-hollow" aria-hidden="true" />
          {T.lastState(T.running)}
        </span>
      );
    }
    return (
      <span className="dx-win-status dx-win-status-run" role="status">
        <span className="dx-dot dx-dot-ok" aria-hidden="true" />
        {T.running}
      </span>
    );
  };

  // ── Render helpers: window frame ──────────────────────────────────────────────────────────
  const renderWinbar = (kind: AiWindowKind, status: ReactNode): ReactNode => (
    <header className="dx-winbar">
      <span className="dx-win-app" aria-hidden="true">
        {windowIcon(kind, 13)}
      </span>
      <h2 className="dx-win-title" data-lf-window-title="true" title={windowTitleOf(kind)}>
        {windowTitleOf(kind)}
      </h2>
      <span className="dx-ro-pill">
        <IconEye size={11} />
        {T.readOnlyPill}
      </span>
      {ended && (
        <span className="dx-ended-tag" data-lf-ended-tag="true">
          {T.endedTag}
        </span>
      )}
      <div className="dx-win-right">
        {status}
        <div className="dx-winctl" role="group" aria-label={T.controlsAria}>
          <button
            type="button"
            className="dx-wbtn"
            data-lf-window-min="true"
            aria-label={T.minimizeAria}
            title={T.minimizeAria}
            onClick={() => minimizeWindow(kind)}
          >
            <IconMin />
          </button>
          <button
            type="button"
            className="dx-wbtn"
            data-lf-window-max="true"
            aria-label={maximized ? T.restoreAria : T.maximizeAria}
            title={maximized ? T.restoreAria : T.maximizeAria}
            aria-pressed={maximized}
            onClick={() => toggleMaximize(kind)}
          >
            {maximized ? <IconRestore /> : <IconMax />}
          </button>
          <button
            type="button"
            className="dx-wbtn"
            data-lf-window-close="true"
            aria-label={T.closeAria}
            title={T.closeAria}
            onClick={() => closeWindow(kind)}
          >
            <IconX />
          </button>
        </div>
      </div>
    </header>
  );

  // ── Render helpers: tail lines ────────────────────────────────────────────────────────────
  const renderTailLine = (line: string, index: number, cursor = false): ReactNode => {
    const marker = cursor ? <span className="dx-cursor" aria-hidden="true" /> : null;
    const okMatch = /^(\s*)([✓✔])(.*)$/.exec(line);
    if (okMatch !== null) {
      return (
        <div className="dx-tl" key={index}>
          <span className="dx-tl-ok">
            {okMatch[1]}
            {okMatch[2]}
          </span>
          {okMatch[3]}
          {marker}
        </div>
      );
    }
    const badMatch = /^(\s*)([✗✘×])(.*)$/.exec(line);
    if (badMatch !== null) {
      return (
        <div className="dx-tl" key={index}>
          <span className="dx-tl-bad">
            {badMatch[1]}
            {badMatch[2]}
          </span>
          {badMatch[3]}
          {marker}
        </div>
      );
    }
    if (ERROR_LINE_RE.test(line) || /^\s*(?:Error|AssertionError|TypeError|ReferenceError)\b/.test(line)) {
      return (
        <div className="dx-tl" key={index}>
          <span className="dx-tl-err">{line}</span>
          {marker}
        </div>
      );
    }
    if (/^\s*(?:>|›|#|at\s)/.test(line) || /^\s*(?:Running|baseURL|trace|npm|vite|pnpm|yarn|cargo)\b/.test(line)) {
      return (
        <div className="dx-tl" key={index}>
          <span className="dx-tl-dim">{line}</span>
          {marker}
        </div>
      );
    }
    return (
      <div className="dx-tl" key={index}>
        {line === "" ? " " : line}
        {marker}
      </div>
    );
  };

  const runFootNote = (): ReactNode => (
    <span className="dx-foot-note">
      <IconEye size={13} />
      {T.tailFootNote}
    </span>
  );
  const runsLink = (label?: string, hideWhenRemote = true): ReactNode => {
    if (hideWhenRemote && remote) {
      return <span className="dx-foot-meta">{T.remoteObserve}</span>;
    }
    return (
      <button
        type="button"
        className="dx-runs-link"
        data-lf-run-runs="true"
        onClick={() => props.onOpenLocalTool("runs", { runId: selectedEntry?.runId ?? null })}
      >
        {label ?? T.runsLink}
        <IconArrow size={11} />
      </button>
    );
  };

  // ── Render helpers: Run window ────────────────────────────────────────────────────────────
  const renderRunBody = (): ReactNode => {
    if (task === null) return null;
    const commandText = (() => {
      if (selectedRecord !== undefined) {
        const line = commandLine(selectedRecord);
        if (line !== "") return line;
      }
      if (selectedEntry !== null && selectedEntry.commandHint !== "") return selectedEntry.commandHint;
      return "—";
    })();

    const startClock = dClockSeconds(startedMs);
    const endClock = dClockSeconds(endedAtMs);
    const durationText = fmtDuration(durationMs);
    const exitFact = (() => {
      if (runFacts === null) return { value: "—", note: ended || !taskRunning ? null : T.notExited };
      if (runFacts.timedOut) return { value: "—", note: T.timedOutWord };
      if (runFacts.exitCode !== null) return { value: String(runFacts.exitCode), note: null };
      if (runFacts.running || liveRun) return { value: "—", note: T.notExited };
      return { value: "—", note: runFailed ? T.exitUnconfirmed : null };
    })();
    const firstOutputText = runFacts !== null && runFacts.firstLineMs !== null ? fmtDuration(runFacts.firstLineMs) : "—";
    const outputText = runFacts !== null && runFacts.outputBytes !== null && runFacts.outputBytes > 0 ? bytes(runFacts.outputBytes) : "—";
    const passedText = runFacts !== null && runFacts.passed !== null && runFacts.total !== null ? `${runFacts.passed} / ${runFacts.total}` : "—";
    const linesReceived = runFacts?.lines ?? 0;

    const hasTail = tailLines.length > 0;
    const tailEmptyLabel = liveRun ? T.tailWaiting : T.tailNone;
    const cursor = liveRun;
    const staleTag =
      frozen && (disconnect || staleData)
        ? (
            <span className="dx-term-tag">
              <IconClock size={11} />
              {T.lastFrameTag(dClockSeconds(shownLastUpdateMs ?? selectedEntry?.frame?.atMs ?? null))}
            </span>
          )
        : null;

    const tailRegion = (options: { head: boolean; tag?: ReactNode; showStuck: boolean; aria?: string }): ReactNode => (
      <div className={"dx-term" + (runFailed ? " dx-term-fail" : "") + (frozen ? " dx-term-stale" : "")}>
        {(options.head || options.tag !== undefined) && (
          <div className="dx-term-head">
            <span className="dx-term-l">
              <span className="dx-dot dx-dot-dark dx-dot-tiny" aria-hidden="true" />
              {T.termHeadAuto}
            </span>
            <span className="dx-term-r">
              {options.tag !== undefined && options.tag}
              {options.head && !frozen && <span className="dx-term-streams">{T.termRight}</span>}
              {options.showStuck &&
                (stuck ? (
                  <span className="dx-term-stuck">
                    <IconDown size={9} />
                    {T.atBottom}
                  </span>
                ) : (
                  <button type="button" className="dx-term-stuck dx-term-latest" data-lf-run-latest="true" onClick={scrollTailToBottom}>
                    {T.backToLatest(newSinceStuck)}
                  </button>
                ))}
            </span>
          </div>
        )}
        <div
          className="dx-term-scroll"
          ref={tailRef}
          tabIndex={0}
          role="region"
          aria-label={options.aria ?? T.tailAria}
          data-lf-run-tail="true"
          onScroll={onTailScroll}
          onKeyDown={onTailKeyDown}
        >
          {hasTail ? (
            <div className="dx-tail-lines">
              {tailLines.map((line, index) => renderTailLine(line, index, cursor && index === tailLines.length - 1))}
            </div>
          ) : (
            <div className="dx-tail-empty">{tailEmptyLabel}</div>
          )}
        </div>
      </div>
    );

    // ── Failure layout (design C 01): error summary + exit code + output fragment ──────────
    if (runFailed) {
      return (
        <div className="dx-winbody dx-winbody-fail">
          <div className="dx-cmdrow dx-cmdrow-meta">
            <div className="dx-cmdline">
              <span className="dx-prompt" aria-hidden="true">$</span>
              <span className="dx-cmd-text" title={commandText}>{commandText}</span>
            </div>
            <div className="dx-cmd-meta">
              <span>
                {T.started} <b>{startClock}</b>
              </span>
              <span className="dx-meta-dot" aria-hidden="true">·</span>
              <span>
                {T.exitedAt} <b>{endClock}</b>
              </span>
              <span className="dx-meta-dot" aria-hidden="true">·</span>
              <span>
                {T.elapsed} <b>{durationText}</b>
              </span>
            </div>
          </div>
          <div className="dx-err-card" data-lf-failure-summary="true">
            <span className="dx-err-mark" aria-hidden="true">
              <IconX size={14} />
            </span>
            <div className="dx-err-main">
              <div className="dx-err-title">{failureSummary !== null ? failureSummary.title : T.failCardTitle}</div>
              {failureSummary === null ? (
                <div className="dx-err-sub">{T.failNoDetail}</div>
              ) : failureSummary.assertion !== null && failureSummary.assertion !== failureSummary.title ? (
                <div className="dx-err-sub">
                  {T.failAssertion} <code>{failureSummary.assertion}</code>
                </div>
              ) : null}
            </div>
            {failureSummary?.actual != null && (
              <div className="dx-err-got">
                <span>{T.failActual}</span>
                <code>{failureSummary.actual}</code>
              </div>
            )}
          </div>
          {tailRegion({ head: false, tag: staleTag, showStuck: false })}
          <div className="dx-winfoot">
            <span className="dx-foot-note">{taskRunning ? T.failureNote : T.endedNote}</span>
            <span className="dx-foot-right">
              <span className="dx-foot-meta">{T.runsMetaOnly}</span>
              {runsLink()}
            </span>
          </div>
        </div>
      );
    }

    // ── Disconnect layout (design C 02): last-known frame, frozen timer, honest footer ──────
    if (disconnect) {
      return (
        <div className="dx-winbody">
          <div className="dx-cmdrow dx-cmdrow-meta">
            <div className="dx-cmdline">
              <span className="dx-prompt" aria-hidden="true">$</span>
              <span className="dx-cmd-text" title={commandText}>{commandText}</span>
            </div>
            <div className="dx-cmd-meta">
              <span>
                {T.started} <b>{startClock}</b>
              </span>
              <span className="dx-meta-dot" aria-hidden="true">·</span>
              <span>
                {T.stoppedAt} <b>{frozenElapsedMs !== null ? aiElapsedClock(frozenElapsedMs) : "—"}</b>
              </span>
            </div>
          </div>
          {tailRegion({ head: true, tag: staleTag, showStuck: false })}
          <div className="dx-winfoot">
            <span className="dx-foot-note">{T.disconnectFoot}</span>
            <span className="dx-foot-right">{runsLink(T.viewHistoryRuns)}</span>
          </div>
        </div>
      );
    }

    // ── Running / finished / ended layout ─────────────────────────────────────────────────
    const singleLayout = showFilm || ended;
    const actionRow =
      activeCall !== null && taskRunning && (runFacts === null || runFacts.running === true || liveRun) ? (
        <div className={"dx-action" + (singleLayout ? " dx-action-plain" : "")}>
          <span className="dx-action-lead">
            <span className="dx-dot dx-dot-ink dx-dot-tiny" aria-hidden="true" />
            {activeCall.state === "running" ? T.actionRun : T.actionWait}
          </span>
          <span className="dx-action-main">{activeCall.title !== "" ? activeCall.title : activeCall.meta !== "" ? activeCall.meta : activeCall.tool}</span>
          {activeCall.tool !== "" && (
            <span className="dx-action-tool">
              <code>{activeCall.tool}</code>
            </span>
          )}
          <span className="dx-action-tail">
            {activeCall.state === "running" ? (
              <>
                <span className="dx-dot dx-dot-ink dx-dot-tiny" aria-hidden="true" />
                {T.streaming}
              </>
            ) : (
              T.waitingResponse
            )}
          </span>
        </div>
      ) : null;

    const factsInline = (
      <div className="dx-facts-inline" aria-label={T.readOnlyPill}>
        <span className="dx-fact">
          <i>{T.started}</i>
          <b>{startClock}</b>
        </span>
        <span className="dx-fact">
          <i>{T.firstOutput}</i>
          <b>{firstOutputText}</b>
        </span>
        <span className="dx-fact">
          <i>{T.output}</i>
          <b>{outputText}</b>
        </span>
        <span className="dx-fact">
          <i>{T.passed}</i>
          <b>{passedText}</b>
        </span>
      </div>
    );

    const factsGrid = (
      <div className="dx-facts-grid" aria-label={T.readOnlyPill}>
        <div className="dx-fact">
          <span className="dx-fact-label">{T.started}</span>
          <span className="dx-fact-val">{startClock}</span>
        </div>
        <div className="dx-fact">
          <span className="dx-fact-label">{T.firstOutput}</span>
          <span className="dx-fact-val">{firstOutputText}</span>
        </div>
        <div className="dx-fact">
          <span className="dx-fact-label">{T.output}</span>
          <span className="dx-fact-val">{outputText}</span>
        </div>
        <div className="dx-fact">
          <span className="dx-fact-label">{T.passed}</span>
          <span className="dx-fact-val">{passedText}</span>
        </div>
        <div className="dx-fact dx-fact-exit">
          <span className="dx-fact-label">{T.exitCode}</span>
          <span className="dx-fact-val">
            {exitFact.value}
            {exitFact.note !== null && <span className="dx-fact-note">{exitFact.note}</span>}
          </span>
        </div>
      </div>
    );

    const heartbeat = (() => {
      if (!singleLayout || !liveRun) return null;
      const lastBeat = beats.length > 0 ? beats[beats.length - 1]! : null;
      const normal = observation.phase === "live" && lastBeat !== null && nowMs - lastBeat < 5000;
      const bars = beats.slice(-32).map((at, index, list) => {
        const next = index < list.length - 1 ? list[index + 1]! : nowMs;
        const gap = Math.max(0, next - at);
        const height = gap < 400 ? 13 : gap < 1200 ? 11 : gap < 2600 ? 9 : gap < 5000 ? 7 : 5;
        return { height, top: index >= list.length - 4 };
      });
      return (
        <div className="dx-hb" aria-label={T.heartbeat}>
          <span className="dx-hb-label">{T.heartbeat}</span>
          <span className="dx-hb-bars" aria-hidden="true">
            {bars.map((bar, index) => (
              <i key={index} style={{ height: `${bar.height}px` }} className={bar.top ? "dx-hb-top" : ""} />
            ))}
          </span>
          <span className={"dx-hb-state" + (normal ? " dx-hb-ok" : "")}>
            <span className={"dx-dot dx-dot-tiny" + (normal ? " dx-dot-ok" : " dx-dot-hollow")} aria-hidden="true" />
            {normal ? T.heartbeatNormal : T.heartbeatWaiting}
          </span>
          <span className="dx-hb-right">
            {T.linesReceived(linesReceived)}
          </span>
        </div>
      );
    })();

    const terminal = tailRegion({
      head: true,
      tag: frozen ? staleTag : undefined,
      showStuck: liveRun
    });

    if (singleLayout) {
      return (
        <div className="dx-winbody">
          <div className="dx-hero">
            <div className="dx-cmdline">
              <span className="dx-prompt" aria-hidden="true">$</span>
              <span className="dx-cmd-text" title={commandText}>{commandText}</span>
            </div>
            {!liveRun && (
              <div className="dx-cmd-meta dx-hero-meta">
                <span>
                  {T.started} <b>{startClock}</b>
                </span>
                <span className="dx-meta-dot" aria-hidden="true">·</span>
                <span>
                  {T.exitedAt} <b>{endClock}</b>
                </span>
                <span className="dx-meta-dot" aria-hidden="true">·</span>
                <span>
                  {T.elapsed} <b>{durationText}</b>
                </span>
              </div>
            )}
            {actionRow}
          </div>
          {factsGrid}
          {heartbeat}
          {terminal}
          <div className="dx-winfoot">
            {runFootNote()}
            <span className="dx-foot-right">{runsLink()}</span>
          </div>
        </div>
      );
    }

    return (
      <div className="dx-winbody">
        <div className="dx-cmdrow">
          <div className="dx-cmdline">
            <span className="dx-prompt" aria-hidden="true">$</span>
            <span className="dx-cmd-text" title={commandText}>{commandText}</span>
          </div>
          {factsInline}
        </div>
        {actionRow}
        {terminal}
        <div className="dx-winfoot">
          {runFootNote()}
          <span className="dx-foot-right">{runsLink()}</span>
        </div>
      </div>
    );
  };

  // ── Render helpers: Browser / Terminal observation windows ────────────────────────────────
  const renderBrowserBody = (): ReactNode => {
    if (task === null) return null;
    const address = dBrowserAddress(task);
    const frame = browserSlot?.frame?.frame ?? null;
    const image = frame !== null && frame.format === "image" && typeof frame.data === "string" && frame.data !== "";
    const placeholder = browserSlot?.placeholder ?? { kind: "waiting" as const, title: T.tailWaiting, note: T.obsNoInput };
    const time = dClockSeconds(browserSlot?.frame?.atMs ?? observation.updatedAtMs);
    return (
      <div className="dx-winbody dx-winbody-browser">
        <div className="dx-bbar" aria-hidden="true">
          <span className="dx-bnav">←</span>
          <span className="dx-bnav dx-bnav-dim">→</span>
          <span className="dx-bnav">⟳</span>
          <span className="dx-urlbar">
            <IconLock size={11} />
            {address.host !== "" ? (
              <>
                <span className="dx-url-host">{address.host}</span>
                <span className="dx-url-path">{address.path}</span>
              </>
            ) : (
              <span className="dx-url-host">{T.addrEmpty}</span>
            )}
            <span className="dx-url-ai">AI</span>
          </span>
        </div>
        <div
          className="dx-obs"
          data-lf-obs="browser"
          data-lf-obs-frame={image ? "image" : undefined}
          data-lf-obs-session={browserPrimary?.sessionId ?? ""}
          data-lf-obs-placeholder-kind={image ? undefined : placeholder.kind}
        >
          <div className="dx-obs-caption" data-lf-observe-label="true">
            <span className="dx-obs-badge">
              <span className="dx-dot dx-dot-dark dx-dot-tiny" aria-hidden="true" />
              {T.obsBrowser}
            </span>
            <span className="dx-obs-time">
              {browserSlot?.note != null ? `${browserSlot.note} · ` : ""}
              {time}
              {ended ? ` · ${T.endedTag}` : ""}
            </span>
          </div>
          {image ? (
            <img
              className="dx-obs-img"
              src={`data:${frame.mime ?? "image/png"};base64,${frame.data ?? ""}`}
              alt={T.obsBrowser}
              draggable={false}
            />
          ) : (
            <ObservationPlaceholder
              title={placeholder.title}
              note={remote ? `${T.remoteObserve} · ${T.obsNoInput}` : `${placeholder.note} · ${T.obsNoInput}`}
            />
          )}
        </div>
      </div>
    );
  };

  const renderTerminalBody = (): ReactNode => {
    if (task === null) return null;
    const frame = terminalSlot?.frame?.frame ?? null;
    const text = frame !== null && frame.format !== "image" ? frame.text ?? frame.tail ?? "" : "";
    const lines = desktopStageTailLines(text);
    const placeholder = terminalSlot?.placeholder ?? { kind: "waiting" as const, title: T.tailWaiting, note: T.obsNoInput };
    const time = dClockSeconds(terminalSlot?.frame?.atMs ?? observation.updatedAtMs);
    const truncated = frame?.truncated === true;
    return (
      <div className="dx-winbody dx-winbody-terminal">
        <div className="dx-obs-caption" data-lf-observe-label="true">
          <span className="dx-obs-badge">
            <span className="dx-dot dx-dot-dark dx-dot-tiny" aria-hidden="true" />
            {T.obsTerminal(terminalOrdinal)}
          </span>
          <span className="dx-obs-time">
            {terminalSlot?.note != null ? `${terminalSlot.note} · ` : ""}
            {time}
            {ended ? ` · ${T.endedTag}` : ""}
          </span>
        </div>
        <div
          className={"dx-term dx-term-obs" + (frozen ? " dx-term-stale" : "")}
          data-lf-obs="terminal"
          data-lf-obs-frame={lines.length > 0 ? "text" : undefined}
          data-lf-obs-placeholder-kind={lines.length > 0 ? undefined : placeholder.kind}
        >
          {lines.length > 0 ? (
            <div
              className="dx-term-scroll"
              tabIndex={0}
              role="region"
              aria-label={T.obsTerminal(terminalOrdinal)}
              data-lf-terminal-tail="true"
            >
              <div className="dx-tail-lines">{lines.map((line, index) => renderTailLine(line, index))}</div>
            </div>
          ) : (
            <ObservationPlaceholder
              title={placeholder.title}
              note={remote ? `${T.remoteObserve} · ${T.obsNoInput}` : `${placeholder.note} · ${T.obsNoInput}`}
            />
          )}
        </div>
        {truncated && <p className="dx-obs-truncated" role="status">{T.tailTruncated}</p>}
        <div className="dx-winfoot">
          {runFootNote()}
          <span className="dx-foot-right">{runsLink()}</span>
        </div>
      </div>
    );
  };

  // ── Window switch helper ─────────────────────────────────────────────────────────────────
  const selectWindowFromOverlay = (kind: AiWindowKind): void => {
    openOrFocus(kind);
    props.onCloseMission();
  };
  const selectRunFromFilm = (entry: TaskRunEntry): void => {
    setRunPick(entry.key);
    openOrFocus("runs");
  };

  // Film metadata for an entry (records are optional; missing metadata stays honest).
  const filmInfoOf = (entry: TaskRunEntry) => {
    const record = entry.runId !== null ? records[entry.runId] : undefined;
    const callState = entry.callState;
    const frameWord = (entry.frame?.frame?.runState ?? "").trim().toLowerCase();
    const sessionWord = (entry.stateWord ?? "").trim().toLowerCase();
    const live =
      record === undefined &&
      (callState === "running" ||
        callState === "pending" ||
        callState === "waiting" ||
        (callState === null && (frameWord === "running" || frameWord === "open" || sessionWord === "running" || sessionWord === "open")));
    const failed =
      record !== undefined
        ? record.timed_out === true || (record.exit_code !== null && record.exit_code !== 0)
        : callState === "failed" || /^(failed|failure|timed_out|timeout)$/.test(frameWord);
    const timedOut = record?.timed_out === true || frameWord === "timed_out" || frameWord === "timeout";
    const word = live
      ? "running"
      : failed
        ? timedOut
          ? "timed_out"
          : "failed"
        : record !== undefined
          ? record.exit_code === null
            ? "signalled"
            : record.exit_code === 0
              ? "succeeded"
              : "failed"
          : callState === "done"
            ? "succeeded"
            : callState === "cancelled"
              ? "cancelled"
              : frameWord !== ""
                ? frameWord
                : sessionWord !== ""
                  ? sessionWord
                  : "unknown";
    const command = record !== undefined ? commandLine(record) : entry.commandHint;
    const durationText = live ? "" : fmtDuration(record !== undefined ? record.duration_ms : entry.call?.ms ?? null);
    const exitText = record !== undefined ? (record.exit_code !== null ? T.filmExit(record.exit_code) : timedOut ? T.timedOutWord : "") : "";
    const tail = entry.frame?.frame?.tail ?? entry.frame?.frame?.text ?? "";
    const progress = desktopPlaywrightProgress(tail);
    const tailLines = desktopStageTailLines(tail);
    const extraText = progress !== null ? T.filmPassed(progress.passed) : tailLines.length > 0 ? T.filmLines(tailLines.length) : "";
    const stateLabel = wordLabel(word, T) || T.unknown;
    const meta = [stateLabel, exitText, durationText, extraText].filter((part) => part !== "").join(listSep);
    return {
      live,
      failed,
      timedOut,
      word,
      command: command !== "" ? command : "—",
      durationText,
      exitText,
      extraText,
      stateLabel,
      meta
    };
  };

  // The live-card action line shows the tool action; for run/terminal calls the scrubbed command
  // summary is more informative than a derived `运行 npm` title (the fixture sends command args).
  const actionTextOf = (call: AiCallView): string => {
    if (call.tool.startsWith("runs.exec") || call.tool.startsWith("terminal.")) {
      const readable = readableArg(call.meta, call.title, call.title !== "" ? call.title : call.tool);
      if (readable !== "") return readable;
    }
    return call.title !== "" ? call.title : call.meta !== "" ? call.meta : call.tool;
  };

  // ── Live strip ───────────────────────────────────────────────────────────────────────────
  const renderLiveCard = (summary: DesktopTaskSummary): ReactNode => {
    const name = summary.task.title.trim() !== "" ? summary.task.title.trim() : T.taskFallback;
    const call = summary.activeCall;
    const actionTitle = call !== null ? actionTextOf(call) : T.liveNoCall;
    const stateLabel = frozen ? T.lastKnown : T.running;
    const startedAt = summary.task.startedAtMs;
    const elapsed =
      summary.elapsedMs === null || startedAt === null
        ? null
        : frozen
          ? Math.max(0, (summary.task.lastActivityMs ?? summary.task.updatedAtMs ?? timerNow) - startedAt)
          : summary.elapsedMs;
    const timerText = elapsed !== null ? aiElapsedClock(elapsed) : "—";
    const tail = summary.tail ?? tails.byTask[summary.task.id] ?? null;
    const tailLine = tail !== null && tail.line.trim() !== "" ? tail.line.trim() : null;
    const tailAt = tail?.atMs ?? null;
    const tailAge = tailAt !== null ? fmtAge(Math.max(0, (frozen ? timerNow : nowMs) - tailAt)) : null;
    const actionForAria = `${call !== null && call.tool !== "" ? `${call.tool} ` : ""}${actionTitle}`.trim();
    return (
      <button
        key={summary.task.id}
        type="button"
        className="dx-live-card"
        data-lf-live-card="true"
        data-lf-live-task={summary.task.id}
        aria-label={T.liveCardAria(name, actionForAria, stateLabel, timerText)}
        onClick={() => selectOther(summary)}
      >
        <span className="dx-lc-top">
          <span className={"dx-lc-state" + (frozen ? " dx-lc-state-muted" : "")}>
            <span className={"dx-dot dx-dot-sm" + (frozen ? " dx-dot-hollow" : " dx-dot-ok")} aria-hidden="true" />
            {stateLabel}
            {summary.hasFailure && <span className="dx-lc-fail">{T.hasFailure}</span>}
          </span>
          <span className="dx-lc-time">{timerText}</span>
        </span>
        <span className="dx-lc-name">
          <span className="dx-lc-ico" aria-hidden="true">
            {windowIcon(call?.window ?? "runs", 15)}
          </span>
          <span className="dx-lc-name-text">{name}</span>
          <IconArrow size={12} />
        </span>
        <span className="dx-lc-action">
          {call !== null && (
            <>
              <code>{call.tool}</code>
              <span className="dx-lc-act">{actionTitle}</span>
            </>
          )}
          {call === null && <span className="dx-lc-act dx-lc-act-muted">{T.liveNoCall}</span>}
        </span>
        <span className="dx-lc-out">
          <span className="dx-lc-out-head">
            <span>{T.liveLatest}</span>
            {tailAge !== null && <span className="dx-lc-out-t">{tailAge}</span>}
          </span>
          <span className="dx-lc-out-val" data-lf-live-tail={summary.task.id}>
            {tailLine !== null ? tailLine : T.liveWaiting}
          </span>
        </span>
      </button>
    );
  };

  const renderLiveStrip = (): ReactNode => {
    if (!showLive) return null;
    return (
      <aside className="dx-side dx-live" data-lf-live-strip="true" aria-label={T.liveStripAria(otherSummaries.length)}>
        <div className="dx-live-head">
          <span className="dx-live-title">{T.liveStrip}</span>
          <span className="dx-live-count">{T.otherTasks(otherSummaries.length)}</span>
        </div>
        <div className="dx-live-list">
          {visibleSummaries.map((summary) => renderLiveCard(summary))}
          {hiddenCount > 0 && (
            <button
              type="button"
              className="dx-live-more"
              data-lf-live-all="true"
              ref={overflowBtnRef}
              onClick={openOverflow}
            >
              {T.liveAll(hiddenCount)}
            </button>
          )}
        </div>
        <div className="dx-live-foot">
          <span aria-hidden="true">
            <IconEye size={13} />
          </span>
          <span>{T.liveFoot}</span>
        </div>
      </aside>
    );
  };

  // ── Execution film ───────────────────────────────────────────────────────────────────────
  const renderFilm = (): ReactNode => {
    if (!showFilm) return null;
    return (
      <aside className="dx-side dx-film" data-lf-film="true" aria-label={T.filmTitle}>
        <div className="dx-film-head">
          <div className="dx-film-title-row">
            <h2 className="dx-film-title">{T.filmTitle}</h2>
            <span className="dx-film-total">
              <b>{runEntries.length}</b> {T.filmTotal(runEntries.length).replace(/^\d+\s*/, "")}
            </span>
          </div>
          <div className="dx-film-sub">{T.filmSub}</div>
        </div>
        <div className="dx-film-list">
          {runEntries.map((entry) => {
            const info = filmInfoOf(entry);
            const isSelected = selectedEntry?.key === entry.key;
            const preview = entry.frame?.frame?.tail ?? entry.frame?.frame?.text ?? "";
            const progress = desktopPlaywrightProgress(preview);
            const previewLines = desktopStageTailLines(preview, 2, 400);
            return (
              <button
                key={entry.key}
                type="button"
                className={"dx-frame" + (info.live ? " dx-frame-live" : "") + (isSelected ? " dx-frame-on" : "")}
                data-lf-film-item="true"
                data-lf-film-run={entry.runId ?? entry.key}
                data-lf-film-current={isSelected ? "true" : "false"}
                aria-pressed={isSelected}
                aria-label={T.filmReview(entry.ordinal, info.command, info.stateLabel, info.meta)}
                onClick={() => selectRunFromFilm(entry)}
              >
                <span className="dx-frame-top">
                  <span className="dx-frame-no">#{entry.ordinal}</span>
                  {info.live ? (
                    <span className="dx-frame-live-state">
                      <span className="dx-dot dx-dot-tiny dx-dot-ink" aria-hidden="true" />
                      {T.filmRunning}
                    </span>
                  ) : (
                    <span className="dx-frame-dur">{info.durationText}</span>
                  )}
                </span>
                <span className="dx-frame-cmd" title={info.command}>{info.command}</span>
                {info.live ? (
                  <span className="dx-frame-live-bottom">
                    <span className="dx-frame-prog" aria-hidden="true">
                      <i style={progress !== null ? { width: `${Math.min(100, Math.max(4, Math.round((progress.passed / Math.max(1, progress.total)) * 100)))}%` } : undefined} />
                    </span>
                    <span>{T.filmWaitingExit}</span>
                  </span>
                ) : (
                  <span className="dx-frame-meta">
                    <span className={"dx-frame-state" + (info.failed ? " dx-frame-state-fail" : " dx-frame-state-ok")}>
                      {info.failed ? <IconX size={10} /> : <IconCheck size={10} />}
                      {info.stateLabel}
                    </span>
                    {info.exitText !== "" && <span className="dx-frame-exit">{info.exitText}</span>}
                    {info.extraText !== "" && <span className="dx-frame-extra">{info.extraText}</span>}
                  </span>
                )}
                {previewLines.length > 0 && !info.live && (
                  <span className="dx-frame-preview" aria-hidden="true">
                    {previewLines.join(" · ")}
                  </span>
                )}
              </button>
            );
          })}
        </div>
        <div className="dx-film-foot">
          <IconArrow size={11} />
          <span>{T.filmFoot}</span>
        </div>
      </aside>
    );
  };

  // ── Idle / local Dock ────────────────────────────────────────────────────────────────────
  const renderLocalDock = (): ReactNode => (
    <nav className="dx-dock dx-dock-local" aria-label={T.dockLocal} data-lf-dock="true" data-lf-dock-mode="local">
      <button
        type="button"
        className="dx-dock-item dx-dock-item-local"
        data-lf-dock-btn="local-terminal"
        aria-label={T.localTerminalAria}
        onClick={() => props.onOpenLocalTool("terminal")}
      >
        <span className="dx-dock-ico" aria-hidden="true">
          <IconTerminal size={16} />
        </span>
        <span className="dx-dock-name">{T.localTerminal}</span>
      </button>
      <button
        type="button"
        className="dx-dock-item dx-dock-item-local"
        data-lf-dock-btn="local-files"
        aria-label={T.localFilesAria}
        onClick={() => props.onOpenLocalTool("files")}
      >
        <span className="dx-dock-ico" aria-hidden="true">
          <IconFiles size={16} />
        </span>
        <span className="dx-dock-name">{T.localFiles}</span>
      </button>
      <button
        type="button"
        className="dx-dock-item dx-dock-item-local"
        data-lf-dock-btn="local-runs"
        aria-label={T.localRunsAria}
        onClick={() => props.onOpenLocalTool("runs")}
      >
        <span className="dx-dock-ico" aria-hidden="true">
          <IconRunsList size={16} />
        </span>
        <span className="dx-dock-name">{T.localRuns}</span>
      </button>
      <button
        type="button"
        className="dx-dock-item dx-dock-item-local"
        data-lf-dock-btn="local-screen"
        aria-label={T.localScreenAria}
        onClick={() => props.onOpenLocalTool("screen")}
      >
        <span className="dx-dock-ico" aria-hidden="true">
          <IconScreen size={16} />
        </span>
        <span className="dx-dock-name">{T.localScreen}</span>
      </button>
    </nav>
  );

  const renderIdle = (): ReactNode => (
    <div className="dx-stage-body dx-stage-idle">
      <div className="dx-idle" data-lf-idle="true" data-lf-desktop-idle="true">
        <div className="dx-idle-art" aria-hidden="true">
          <svg viewBox="0 0 104 68" width="124" height="81">
            <rect className="dx-ia-card" x="2" y="16" width="48" height="32" rx="7" strokeWidth="1.2" />
            <rect className="dx-ia-soft" x="9" y="25" width="16" height="3" rx="1.5" />
            <rect className="dx-ia-pale" x="9" y="32" width="26" height="3" rx="1.5" />
            <rect className="dx-ia-pale" x="9" y="39" width="20" height="3" rx="1.5" />
            <rect className="dx-ia-card-front" x="26" y="10" width="48" height="32" rx="7" strokeWidth="1.2" />
            <rect className="dx-ia-mid" x="33" y="19" width="20" height="3" rx="1.5" />
            <rect className="dx-ia-pale" x="33" y="26" width="28" height="3" rx="1.5" />
            <rect className="dx-ia-pale" x="33" y="33" width="16" height="3" rx="1.5" />
            <rect className="dx-ia-dark" x="50" y="28" width="50" height="36" rx="8" />
            <circle className="dx-ia-white" cx="59" cy="38" r="2" />
            <rect className="dx-ia-white-soft" x="65" y="36" width="24" height="3.4" rx="1.7" />
            <rect className="dx-ia-white-ghost" x="59" y="45" width="30" height="3.4" rx="1.7" />
            <rect className="dx-ia-white-ghost" x="59" y="52" width="20" height="3.4" rx="1.7" />
          </svg>
        </div>
        <div className="dx-idle-text" role="status">
          <h2 className="dx-idle-title">{T.idleTitle}</h2>
          <p className="dx-idle-wait">{T.idleWait}</p>
          <p className="dx-idle-note">{remote ? T.idleRemote : T.idleNote}</p>
        </div>
        {!remote && (
          <button
            type="button"
            className="dx-access"
            data-lf-browser-access="true"
            data-lf-access-link="true"
            aria-label={T.accessAria}
            onClick={() => {
              if (props.onNavAccess !== undefined) props.onNavAccess();
              else props.onOpenMCP();
            }}
          >
            <span className="dx-access-k">{T.accessK}</span>
            <span className="dx-access-v">{T.accessV}</span>
            <IconArrow size={11} />
          </button>
        )}
      </div>
      {!remote && (
        <div className="dx-idle-dock">
          <div className="dx-dock-label">{T.idleDockLabel}</div>
          {renderLocalDock()}
        </div>
      )}
    </div>
  );

  // ── Docks / caption ──────────────────────────────────────────────────────────────────────
  const dockOpen = (kind: AiWindowKind): boolean => !closed.has(kind) && !minimized.has(kind);
  const renderTaskDock = (): ReactNode => (
    <nav className="dx-dock dx-dock-task" aria-label={T.dockCurrentTask} data-lf-dock="true" data-lf-dock-mode="task">
      <button
        type="button"
        className={"dx-dock-item" + (activeWindow === "runs" && !activeHidden ? " dx-dock-item-on" : "")}
        data-lf-dock-btn="run"
        aria-label={T.dockRunAria}
        aria-pressed={activeWindow === "runs" && !activeHidden}
        onClick={() => openOrFocus("runs")}
      >
        <IconRun size={14} />
        <span>{T.dockRun}</span>
      </button>
      {taskWindows
        .filter((kind) => kind === "browser" || kind === "terminal")
        .map((kind) => (
          <button
            key={kind}
            type="button"
            className={"dx-dock-item" + (activeWindow === kind && !activeHidden ? " dx-dock-item-on" : "")}
            data-lf-dock-btn={kind}
            aria-label={kind === "browser" ? T.dockBrowserAria : T.dockTerminalAria}
            aria-pressed={activeWindow === kind && !activeHidden}
            onClick={() => openOrFocus(kind)}
          >
            {windowIcon(kind, 14)}
            <span>{kind === "browser" ? T.dockBrowser : T.dockTerminal}</span>
          </button>
        ))}
      <span className="dx-dock-sep" aria-hidden="true" />
      <button
        type="button"
        className={"dx-dock-item" + (props.missionOpen ? " dx-dock-item-on" : "")}
        data-lf-dock-btn="mission"
        aria-label={T.dockMissionAria}
        aria-pressed={props.missionOpen}
        onClick={props.onOpenMission}
      >
        <IconOverview size={14} />
        <span>{T.dockMission}</span>
      </button>
    </nav>
  );

  const caption = (() => {
    if (idle) return null;
    if (disconnect) {
      return (
        <div className="dx-caption dx-caption-muted" data-lf-stage-caption="true" role="status">
          <span className="dx-dot dx-dot-hollow" aria-hidden="true" />
          {lastUpdateMs !== null ? T.disconnectedData(fmtAge(nowMs - lastUpdateMs)) : T.disconnectedWaiting}
        </div>
      );
    }
    if (staleData) {
      return (
        <div className="dx-caption dx-caption-muted" data-lf-stage-caption="true" role="status">
          <span className="dx-dot dx-dot-hollow" aria-hidden="true" />
          {lastUpdateMs !== null ? T.dataStale(fmtAge(nowMs - lastUpdateMs), dClockSeconds(lastUpdateMs)) : T.disconnectedWaiting}
        </div>
      );
    }
    if (hasRunning) {
      return (
        <div className="dx-caption" data-lf-stage-caption="true" role="status">
          <span className="dx-dot dx-dot-ok dx-cap-dot" aria-hidden="true" />
          <b>{T.live}</b>
          {lastUpdateMs !== null && (
            <>
              <span className="dx-cap-sep" aria-hidden="true" />
              <span>{T.lastEvent(fmtAge(nowMs - lastUpdateMs))}</span>
            </>
          )}
          {showFilm && addedLines > 0 && (
            <>
              <span className="dx-cap-sep" aria-hidden="true" />
              <span>{T.outputAdded(addedLines)}</span>
            </>
          )}
        </div>
      );
    }
    return (
      <div className="dx-caption dx-caption-muted" data-lf-stage-caption="true" role="status">
        <span className="dx-dot dx-dot-hollow" aria-hidden="true" />
        {lastUpdateMs !== null ? T.endedCaption(fmtAge(nowMs - lastUpdateMs)) : T.endedCaptionNoEvent}
      </div>
    );
  })();

  // ── Stagebar ─────────────────────────────────────────────────────────────────────────────
  const subLabel = idle
    ? T.subIdle
    : task === null
      ? T.subNoTask
      : ended
        ? T.subEnded
        : running.length >= 2
          ? T.subMulti
          : T.subSingle;
  const followAria = props.follow ? T.followOnAria : T.followOffAria(titleOfTask);

  const stagebar = (
    <div className="dx-stagebar" data-lf-stagebar="true">
      <div className="dx-sb-left">
        <span className="dx-sb-dot" aria-hidden="true" />
        <h2 className="dx-sb-title">{T.operating}</h2>
        <span className="dx-sb-sub" data-lf-stage-sub="true">{subLabel}</span>
      </div>
      {task !== null && taskWindows.length > 1 && (
        <div className="dx-wtabs" role="tablist" aria-label={T.tabsLabel}>
          {taskWindows.map((kind) => {
            const selected = activeWindow === kind && !activeHidden;
            return (
              <button
                key={kind}
                type="button"
                role="tab"
                aria-selected={selected}
                aria-controls="dx-stage-panel"
                className={"dx-wtab" + (selected ? " dx-wtab-on" : "")}
                data-lf-window-tab={kind}
                data-lf-window-tab-active={selected ? "true" : "false"}
                data-lf-window-tab-open={dockOpen(kind) ? "true" : "false"}
                onClick={() => openOrFocus(kind)}
              >
                {windowIcon(kind, 13)}
                <span>{windowLabelOf(kind)}</span>
                <i className="dx-wtab-dot" aria-hidden="true" />
              </button>
            );
          })}
        </div>
      )}
      <div className="dx-sb-right">
        {task !== null && (
          <div className="dx-follow-wrap">
            <button
              type="button"
              role="switch"
              aria-checked={props.follow}
              aria-label={followAria}
              aria-disabled={disconnect ? "true" : undefined}
              className={"dx-follow" + (disconnect ? " dx-follow-frozen" : "")}
              data-lf-follow="true"
              data-lf-follow-state={props.follow ? "on" : "off"}
              onClick={toggleFollow}
            >
              <span className="dx-toggle" aria-hidden="true">
                <i />
              </span>
              <span className="dx-follow-label">{T.followAi}</span>
              <span className="dx-follow-badge">{props.follow ? T.followOn : T.pinned(titleOfTask)}</span>
            </button>
            {!props.follow && (
              <button
                type="button"
                className="dx-follow-resume"
                data-lf-follow-on="true"
                aria-disabled={disconnect ? "true" : undefined}
                onClick={toggleFollow}
              >
                {T.resumeFollow}
              </button>
            )}
          </div>
        )}
        {!remote && (
          <button
            type="button"
            className="dx-local-tools"
            data-lf-local-tools-open="true"
            aria-label={T.localToolsAria}
            title={T.localToolsAria}
            onClick={() => props.onOpenLocalTool("terminal")}
          >
            <IconLocalTools size={14} />
            <span>{T.localTools}</span>
          </button>
        )}
        <button
          type="button"
          className="dx-icon-btn"
          data-lf-fullscreen="true"
          aria-label={fullscreen ? T.exitFullscreenAria : T.fullscreenAria}
          title={fullscreen ? T.exitFullscreenAria : T.fullscreenAria}
          aria-pressed={fullscreen}
          onClick={() => setFullscreen((value) => !value)}
        >
          {fullscreen ? <IconShrink /> : <IconExpand />}
        </button>
      </div>
    </div>
  );

  // ── Main window ──────────────────────────────────────────────────────────────────────────
  const mainWindow = ((): ReactNode => {
    if (task === null) {
      if (idle) return null;
      // Running tasks exist but none is selected yet: an honest neutral card, never fake output.
      return (
        <div className="dx-nowin" data-lf-no-task="true" data-lf-main-window="none" role="status">
          <span className="dx-nowin-art" aria-hidden="true">
            <IconEye size={22} />
          </span>
          <h2 className="dx-nowin-title">{T.noTaskTitle}</h2>
          <p className="dx-nowin-body">{T.noTaskBody}</p>
        </div>
      );
    }
    if (activeHidden) {
      return (
        <div className="dx-hidden-window" data-lf-main-window={activeWindow} data-lf-window-hidden="true" role="status">
          <span className="dx-hidden-art" aria-hidden="true">
            {windowIcon(activeWindow, 20)}
          </span>
          <b className="dx-hidden-title">{T.windowHiddenTitle}</b>
          <span className="dx-hidden-body">{T.windowHiddenBody}</span>
        </div>
      );
    }
    const kind = activeWindow;
    const status = kind === "runs" ? renderRunStatus() : renderObsStatus();
    const body = kind === "runs" ? renderRunBody() : kind === "browser" ? renderBrowserBody() : renderTerminalBody();
    return (
      <section
        className={
          "dx-win" +
          (kind === "runs" ? " dx-win-run" : " dx-win-obs") +
          (runFailed && kind === "runs" ? " dx-win-failed" : "") +
          (maximized ? " dx-win-maxed" : "")
        }
        role="region"
        aria-label={windowTitleOf(kind)}
        data-lf-window={kind}
        data-lf-main-window={kind}
        data-lf-failure={runFailed && kind === "runs" ? "true" : undefined}
        data-lf-ended={ended && kind === "runs" ? "true" : undefined}
        data-lf-window-visible="true"
      >
        {renderWinbar(kind, status)}
        {body}
      </section>
    );
  })();

  // ── Overview overlay (`窗口总览`) ─────────────────────────────────────────────────────────
  const overview = props.missionOpen && task !== null ? (
    <div
      className="dx-overlay"
      data-lf-overview="true"
      role="dialog"
      aria-modal="true"
      aria-label={T.windowOverview}
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) props.onCloseMission();
      }}
    >
      <div className="dx-overview" ref={overviewRef} onKeyDown={onOverviewKeyDown}>
        <div className="dx-overview-head">
          <div className="dx-overview-titles">
            <h2 className="dx-overview-title">{T.windowOverview}</h2>
            <p className="dx-overview-sub">{T.overviewNote}</p>
          </div>
          <button
            type="button"
            className="dx-overview-close"
            data-lf-overview-close="true"
            aria-label={T.overviewClose}
            onClick={props.onCloseMission}
          >
            <IconX size={14} />
          </button>
        </div>
        <div className="dx-overview-grid">
          {taskWindows.map((kind) => {
            const visible = dockOpen(kind);
            const active = activeWindow === kind && visible;
            return (
              <button
                key={kind}
                type="button"
                className={"dx-overview-card" + (active ? " dx-overview-card-on" : "")}
                data-lf-overview-card={kind}
                data-lf-mission-card={kind}
                data-lf-overview-open={visible ? "true" : "false"}
                onClick={() => selectWindowFromOverlay(kind)}
              >
                <span className="dx-overview-card-head">
                  <span className="dx-overview-card-name">
                    {windowIcon(kind, 15)}
                    {windowLabelOf(kind)}
                  </span>
                  <span className={"dx-overview-card-state" + (visible ? "" : " dx-overview-card-state-off")}>
                    <span className={"dx-dot dx-dot-tiny" + (visible ? " dx-dot-ok" : " dx-dot-hollow")} aria-hidden="true" />
                    {visible ? T.overviewShown : T.overviewHidden}
                  </span>
                </span>
                <span className="dx-overview-card-title">{windowTitleOf(kind)}</span>
                <span className="dx-overview-preview" aria-hidden="true">
                  {kind === "runs" && tailLines.length > 0 ? (
                    <span className="dx-overview-preview-lines">
                      {tailLines.slice(-4).map((line, index) => renderTailLine(line, index))}
                    </span>
                  ) : kind === "browser" &&
                    browserSlot?.frame?.frame?.format === "image" &&
                    browserSlot.frame.frame.data !== undefined ? (
                    <img
                      className="dx-overview-preview-img"
                      src={`data:${browserSlot.frame.frame.mime ?? "image/png"};base64,${browserSlot.frame.frame.data}`}
                      alt=""
                      draggable={false}
                    />
                  ) : kind === "terminal" && terminalSlot?.frame?.frame?.format !== "image" && (terminalSlot?.frame?.frame?.text ?? terminalSlot?.frame?.frame?.tail ?? "") !== "" ? (
                    <span className="dx-overview-preview-lines">
                      {desktopStageTailLines(terminalSlot?.frame?.frame?.text ?? terminalSlot?.frame?.frame?.tail ?? "", 4, 800).map((line, index) => renderTailLine(line, index))}
                    </span>
                  ) : (
                    <span className="dx-overview-preview-empty">{T.readOnlyPill}</span>
                  )}
                </span>
              </button>
            );
          })}
        </div>
      </div>
    </div>
  ) : null;

  // ── `+N · 查看全部` overflow dialog ──────────────────────────────────────────────────────
  const overflowDialog = overflowOpen && otherSummaries.length > 0 ? (
    <div
      className="dx-overlay"
      data-lf-live-overflow="true"
      role="dialog"
      aria-modal="true"
      aria-label={T.liveAllTitle}
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) setOverflowOpen(false);
      }}
    >
      <div className="dx-overflow" ref={overflowRef} onKeyDown={onOverflowKeyDown}>
        <div className="dx-overview-head">
          <div className="dx-overview-titles">
            <h2 className="dx-overview-title">{T.liveAllTitle}</h2>
            <p className="dx-overview-sub">{T.liveAllSub}</p>
          </div>
          <button
            type="button"
            className="dx-overview-close"
            data-lf-live-overflow-close="true"
            aria-label={T.close}
            onClick={() => setOverflowOpen(false)}
          >
            <IconX size={14} />
          </button>
        </div>
        <div className="dx-overflow-list">
          {otherSummaries.map((summary) => {
            const name = summary.task.title.trim() !== "" ? summary.task.title.trim() : T.taskFallback;
            const call = summary.activeCall;
            const startedAt = summary.task.startedAtMs;
            const elapsed =
              summary.elapsedMs === null || startedAt === null
                ? null
                : frozen
                  ? Math.max(0, (summary.task.lastActivityMs ?? summary.task.updatedAtMs ?? timerNow) - startedAt)
                  : summary.elapsedMs;
            const timerText = elapsed !== null ? aiElapsedClock(elapsed) : "—";
            return (
              <button
                key={summary.task.id}
                type="button"
                className="dx-overflow-item"
                data-lf-live-overflow-item={summary.task.id}
                onClick={() => selectOther(summary)}
              >
                <span className="dx-overflow-name">
                  <span className={"dx-dot dx-dot-sm" + (frozen ? " dx-dot-hollow" : " dx-dot-ok")} aria-hidden="true" />
                  <span className="dx-overflow-name-text">{name}</span>
                  {summary.hasFailure && <span className="dx-lc-fail">{T.hasFailure}</span>}
                </span>
                <span className="dx-overflow-meta">
                  {call !== null ? `${call.tool} · ${actionTextOf(call)}` : T.liveNoCall}
                  <span className="dx-overflow-time">{timerText}</span>
                </span>
              </button>
            );
          })}
        </div>
      </div>
    </div>
  ) : null;

  // ── Assemble stage surface ───────────────────────────────────────────────────────────────
  const stageMode = idle
    ? "idle"
    : ended
      ? "ended"
      : disconnect
        ? "disconnect"
        : runFailed && activeWindow === "runs"
          ? "failure"
          : showLive
            ? "multi"
            : "single";

  return (
    <main
      className={"dx-stage" + (fullscreen ? " dx-stage-fullscreen" : "")}
      id="main"
      tabIndex={-1}
      data-lf-main="true"
      data-lf-stage="true"
      data-lf-stage-mode={stageMode}
      data-lf-ended={ended ? "true" : undefined}
    >
      {stagebar}
      <div className={"dx-stage-surface" + (maximized ? " dx-stage-maxed" : "")} data-lf-stage-surface="true">
        <div className="dx-surface-deco" aria-hidden="true" />
        {disconnect && (
          <div className="dx-banner" data-lf-disconnect="true" role="alert">
            <div className="dx-banner-row">
              <span className="dx-banner-icon" aria-hidden="true">
                <IconReconnect size={14} />
              </span>
              <span className="dx-banner-title">{T.disconnectTitle}</span>
              <span className="dx-banner-sep" aria-hidden="true" />
              <span className="dx-banner-time">
                {shownLastUpdateMs !== null ? T.disconnectUpdated(dClockSeconds(shownLastUpdateMs), fmtAge(nowMs - shownLastUpdateMs)) : T.disconnectWaiting}
              </span>
            </div>
            <div className="dx-banner-row dx-banner-row2">
              <span className="dx-banner-known">
                <span className="dx-dot dx-dot-hollow" aria-hidden="true" />
                {T.disconnectLastKnown(running.length)}
              </span>
              <span className="dx-banner-auto">{T.disconnectAuto}</span>
            </div>
          </div>
        )}

        {idle ? (
          renderIdle()
        ) : (
          <>
            <div className={"dx-stage-body" + (hasSide ? " dx-has-side" : "")}>
              <div className="dx-main-col" id="dx-stage-panel" role={task !== null && taskWindows.length > 1 ? "tabpanel" : undefined}>
                {mainWindow}
              </div>
              {renderLiveStrip()}
              {renderFilm()}
            </div>
            <div className="dx-stage-foot">
              {caption}
              {task !== null && renderTaskDock()}
            </div>
          </>
        )}

        {overview}
        {overflowDialog}
      </div>
    </main>
  );
}
