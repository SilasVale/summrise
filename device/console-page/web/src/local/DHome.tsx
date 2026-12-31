/**
 * The 2026-12-27 workbench home: a recent-tasks column and ONE read-only task thread.
 *
 * The thread answers three questions — what the AI is doing, whether the operator can stop it,
 * and what just happened. Every entry comes from existing records (calls, observation frames,
 * args, reasons); no user-prompt bubble is fabricated because the protocol records no prompt,
 * and a call without a frame has no invented output. The page stays read-only: there is no
 * pause/approval/takeover/end/retry control here; stopping/resuming is the desktop tray
 * (Stop/Resume AI Work); the script break-glass path lives in advanced material. While a local
 * task runs, `操作显示` shows the live observe frames and current action above the record (with
 * an expanded view); `本机工具` opens the local Terminal/Files/Runs/Screen drawer.
 */
import { useEffect, useRef, useState } from "react";
import { Modal } from "../Modal";
import { useLocale, useTr } from "./locale";
import { useAiCopy } from "./localAiCopy";
import type { AiTask, AiTaskView } from "./localAiModel";
import type { ObserveState } from "./observeState";
import { DLiveDisplay } from "./DLiveDisplay";
import { RelatedRecordsChips, SaveAsRecordForm } from "./DRecordsWorkbenchBits";
import { prefillRecordForm, type RecordFields, type RelatedRecordChip } from "./dRecordsModel";
import { failureCopy, recordsFailureFrom, type RecordsFailure } from "./recordsApi";
import type { WorkbenchRecordSaveResult } from "./useWorkbenchRecords";
import { liveSignals } from "./dLiveModel";
import { trapTabKey } from "./focusTrap";
import { desktopTaskHasFailure } from "./dDesktopModel";
import { trayResume, trayStop, trayStopOrResume } from "./trayCopy";
import {
  endedTestTaskCount,
  formatClock,
  formatDuration,
  isTestTask,
  otherRunningTasks,
  recentTaskMeta,
  taskOriginLabel,
  taskStateLabel,
  threadEntries,
  type ThreadEntry
} from "./dHomeModel";

export type DHomeProps = {
  machineName: string;
  /** All known tasks newest first (local device tasks, or the read-only group list on a remote machine). */
  tasks: readonly AiTask[];
  selectedTask: AiTask | null;
  selectedView: AiTaskView | null;
  onSelectTask: (id: string) => void;
  observation: ObserveState;
  feedLive: boolean;
  /** True while the live feed is still opening for the first time; no lost-connection claim yet. */
  feedConnecting?: boolean;
  /** True once the live feed reached `live` at least once; a later drop is a real reconnect. */
  feedEverLive?: boolean;
  operatorPaused: boolean;
  remote: boolean;
  nowMs: number;
  /** Open 设置 → AI 接入 (the empty/connect CTA). */
  onOpenAccess: () => void;
  /** Open the local tools drawer (this machine's Terminal/Files/Runs/Screen). */
  onOpenTools: () => void;
  /** Clear ended release/acceptance probe tasks on this machine (never shown on a remote target). */
  onClearTestTasks?: () => void;
  /** True while the clear request is in flight (the action stays disabled and says so). */
  clearTestBusy?: boolean;
  /** Plain small failure line for the clear action; null/empty when there is nothing to say. */
  clearTestError?: string | null;
  /** What the last successful clear did, so the page can say what was removed and what stayed. */
  clearTestResult?: { cleared: number; keptRunning: number; selectedCleared: boolean } | null;
  /** Task-list read state; a failed/loading read must not pretend there are zero tasks. */
  tasksState?: "connecting" | "ok" | "failed";
  /** Short, real detail for a failed task-list read (local-service failure or server reason). */
  tasksReadDetail?: string | null;
  /** Re-read the task list after a failure. */
  onRetryTasks?: () => void;
  /** Selected task's activity-record read state ("ok" when it is already observed, e.g. remote). */
  detailState?: "loading" | "ok" | "failed";
  /** Short, real detail for a failed activity-record read. */
  detailError?: string | null;
  /** Re-read the selected task's activity record after a failure. */
  onRetryDetail?: () => void;
  /** Connected/recent AI credentials from `/api/local/clients`; null while unknown. */
  connectedClients?: number | null;
  /** Related operation records for the selected local task (empty on a remote machine). */
  relatedRecords?: readonly RelatedRecordChip[];
  /** Related-records read state; idle for a remote machine (nothing is requested). */
  relatedState?: "idle" | "loading" | "ok" | "failed";
  /** Normalized related-records read failure, shown as cause + next step with Retry. */
  relatedError?: RecordsFailure | null;
  /** Re-read the selected task's related records after a failure. */
  onRetryRelated?: () => void;
  /** Operation-record count per local task id, for the task-row marker. */
  recordCounts?: Readonly<Record<string, number>>;
  /** Open one operation record (routes to the records page). */
  onOpenRecord?: (id: string) => void;
  /** Save the selected task as a linked operation record; the parent owns the tool call. */
  onSaveRecord?: (fields: RecordFields, key: string) => Promise<WorkbenchRecordSaveResult>;
};

const DONE_MARK = "✓";
const FAIL_MARK = "✕";
const CANCEL_MARK = "–";
const WAIT_MARK = "…";

function entryMark(state: ThreadEntry["state"]): string {
  switch (state) {
    case "done":
      return DONE_MARK;
    case "failed":
    case "denied":
    case "refused":
    case "expired":
      return FAIL_MARK;
    case "cancelled":
      return CANCEL_MARK;
    case "waiting":
      return WAIT_MARK;
    default:
      return "";
  }
}

function entryStateWord(state: ThreadEntry["state"], tr: (zh: string, en: string) => string): string | null {
  switch (state) {
    case "running":
      return tr("运行中…", "Running…");
    case "cancelled":
      return tr("已取消", "Cancelled");
    case "failed":
    case "denied":
    case "refused":
      return tr("失败", "Failed");
    case "expired":
      return tr("已过期", "Expired");
    case "waiting":
      return tr("等待中", "Waiting");
    case "pending":
      return tr("待执行", "Pending");
    default:
      return null;
  }
}

function clampArgs(text: string, expanded: boolean): string {
  if (expanded || text.length <= 120) return text;
  return text.slice(0, 104).trimEnd() + "…";
}

function outputLines(text: string, expanded: boolean): { shown: string; clipped: boolean } {
  const lines = text.split(/\r?\n/);
  const many = lines.length > 6 || text.length > 520;
  if (expanded || !many) return { shown: text, clipped: false };
  const shown = lines.slice(0, 6).join("\n");
  return { shown: text.length > 520 ? shown.slice(0, 520) : shown, clipped: true };
}

function ThreadImageButton(props: {
  entry: ThreadEntry;
  alt: string;
  onOpen: (src: string, alt: string, opener: HTMLButtonElement) => void;
}) {
  const image = props.entry.image;
  if (image === null) return null;
  const src = `data:${image.mime};base64,${image.data}`;
  return (
    <button
      type="button"
      className="dh-thumb"
      data-lf-thread-image={props.entry.trace ?? props.entry.key}
      onClick={(event) => props.onOpen(src, props.alt, event.currentTarget)}
      title={props.alt}
    >
      <img src={src} alt={props.alt} loading="lazy" />
      <span className="dh-thumb-cap">{props.alt}</span>
    </button>
  );
}

export function DHome(props: DHomeProps) {
  const tr = useTr();
  const C = useAiCopy();
  const [locale] = useLocale();
  const { tasks, selectedTask, selectedView, observation, remote, nowMs } = props;
  const tasksState = props.tasksState ?? "ok";
  const tasksReadDetail = props.tasksReadDetail ?? "";
  const feedEverLive = props.feedEverLive ?? true;
  const detailState = props.detailState ?? "ok";
  const detailError = props.detailError ?? "";
  const connectedClients = props.connectedClients ?? null;
  const relatedRecords = props.relatedRecords ?? [];
  const relatedState = props.relatedState ?? "idle";
  const relatedError = props.relatedError ?? null;
  const recordCounts = props.recordCounts ?? {};
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [imageOpen, setImageOpen] = useState<{ src: string; alt: string } | null>(null);
  const imageModalRef = useRef<HTMLDivElement | null>(null);
  const imageOpenerRef = useRef<HTMLElement | null>(null);
  const [saveOpen, setSaveOpen] = useState<{ key: string } | null>(null);
  const [saveBusy, setSaveBusy] = useState(false);
  const [saveError, setSaveError] = useState<RecordsFailure | null>(null);
  const [savedRecord, setSavedRecord] = useState<{ id: string; title: string } | null>(null);
  const saveNonceRef = useRef(0);
  const selectedTaskIdRef = useRef<string | null>(selectedTask?.id ?? null);
  selectedTaskIdRef.current = selectedTask?.id ?? null;
  useEffect(() => {
    setExpanded({});
    setImageOpen(null);
    // A task switch starts with no open save dialog, stale save failure or old success line.
    setSaveOpen(null);
    setSaveBusy(false);
    setSaveError(null);
    setSavedRecord(null);
  }, [selectedTask?.id]);
  useEffect(() => {
    if (imageOpen === null) {
      const opener = imageOpenerRef.current;
      imageOpenerRef.current = null;
      if (opener !== null && opener.isConnected) opener.focus();
      return;
    }
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        setImageOpen(null);
        return;
      }
      if (event.key === "Tab") trapTabKey(event, imageModalRef.current);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [imageOpen]);

  const otherTasks = otherRunningTasks(tasks, selectedTask?.id ?? null);
  const others = otherTasks.length;
  const clearable = endedTestTaskCount(tasks);
  const runningTestTasks = tasks.filter((task) => isTestTask(task) && task.state === "running").length;
  const clearBusy = props.clearTestBusy === true;
  const clearError = props.clearTestError ?? "";
  const clearResult = props.clearTestResult ?? null;
  const listPaused = !remote && props.operatorPaused;
  // The local pause governs only this machine; a remote task's own paused flag still shows.
  const paused = selectedTask !== null && (selectedTask.paused || (!remote && props.operatorPaused));
  const history = selectedTask !== null && selectedTask.state !== "running" && selectedTask.state !== "handed_over";
  const entries = threadEntries({ task: selectedTask, view: selectedView, observation, locale });
  const disconnected = selectedTask !== null && selectedTask.state === "running" && selectedTask.aiDetached;
  // Frames are never persisted: a past task opened fresh has no final frame to keep. When a
  // watched local task ends, the retained frame stays in the card in a terminal `已结束` state.
  // A remote running Task also gets the read-only card from the remote observation stream; a
  // remote ended Task does not keep a final-frame card here.
  const retainedFinalFrame = history && Object.keys(liveSignals(observation)).length > 0;
  const showLiveDisplay =
    selectedTask !== null && (selectedTask.state === "running" || (!remote && retainedFinalFrame));
  const connectedIdle = tasks.length === 0 && !remote && connectedClients !== null && connectedClients > 0;

  const toggle = (key: string) => setExpanded((current) => ({ ...current, [key]: !current[key] }));

  // One idempotency key per dialog opening: retrying the same form reuses its key, while a later
  // "保存为操作档案 / 再存一条" gets a fresh nonce and therefore creates a second record.
  const openSaveRecord = () => {
    if (selectedTask === null || props.onSaveRecord === undefined) return;
    saveNonceRef.current += 1;
    const key = `operator-task:${selectedTask.id}:${Date.now()}-${saveNonceRef.current}`;
    setSaveOpen({ key });
    setSaveBusy(false);
    setSaveError(null);
  };

  const closeSaveRecord = () => {
    if (saveBusy) return;
    setSaveOpen(null);
    setSaveError(null);
  };

  const submitSaveRecord = async (fields: RecordFields) => {
    if (saveOpen === null || props.onSaveRecord === undefined || saveBusy || selectedTask === null) return;
    const taskId = selectedTask.id;
    const key = saveOpen.key;
    setSaveBusy(true);
    setSaveError(null);
    try {
      const result = await props.onSaveRecord(fields, key);
      // The operator may have switched tasks while the save was in flight; the old task's
      // success/error must not land on the new thread.
      if (selectedTaskIdRef.current !== taskId) return;
      if (result.ok) {
        setSaveOpen(null);
        setSaveBusy(false);
        setSavedRecord({ id: result.id, title: result.title });
      } else {
        setSaveBusy(false);
        setSaveError(result.error);
      }
    } catch (cause) {
      if (selectedTaskIdRef.current !== taskId) return;
      setSaveBusy(false);
      setSaveError(recordsFailureFrom(cause));
    }
  };

  const recentColumn = (
    <aside className="dh-tasks" data-lf-recent-tasks="true" aria-label={tr("最近任务", "Recent tasks")}>
      <div className="dh-tasks-head">
        <span>{tr("任务", "Tasks")}</span>
        <span className="n">{tr(`${tasks.length} 条`, `${tasks.length} total`)}</span>
      </div>
      {!remote && (clearable > 0 || clearError !== "" || clearResult !== null) && (
        <div className="dh-tasks-clear">
          {clearable > 0 && (
            <button
              type="button"
              className="dh-clear-tests"
              data-lf-clear-test-tasks="true"
              disabled={clearBusy}
              title={tr(
                "只清除已结束的发布验证测试任务；不会中断正在运行的任务，也不会删除真实任务或记录。",
                "Removes only ended release-check test tasks; it never interrupts running tasks or removes real tasks or records."
              )}
              onClick={() => props.onClearTestTasks?.()}
            >
              {clearBusy
                ? tr("正在清除…", "Clearing…")
                : tr(`清除发布测试任务 (${clearable})`, `Clear release test tasks (${clearable})`)}
            </button>
          )}
          {clearable > 0 && (
            <p className="dh-clear-scope" data-lf-clear-test-scope="true">
              {tr(
                runningTestTasks > 0
                  ? `将清除 ${clearable} 条已结束的发布验证测试任务；另有 ${runningTestTasks} 条运行中的测试任务会保留。`
                  : `将清除 ${clearable} 条已结束的发布验证测试任务；正在运行的任务会保留。`,
                runningTestTasks > 0
                  ? `Clears ${clearable} ended release-check test ${clearable === 1 ? "task" : "tasks"}; ${runningTestTasks} running test ${runningTestTasks === 1 ? "task" : "tasks"} will be kept.`
                  : `Clears ${clearable} ended release-check test ${clearable === 1 ? "task" : "tasks"}; running tasks are kept.`
              )}
            </p>
          )}
          {clearResult !== null && (
            <p className="dh-clear-notice" role="status" data-lf-clear-test-notice="true">
              {tr(
                `已清除 ${clearResult.cleared} 条发布验证测试任务${
                  clearResult.keptRunning > 0 ? `；另有 ${clearResult.keptRunning} 条运行中的测试任务保留` : ""
                }。${
                  clearResult.selectedCleared
                    ? "原选中的测试任务已清除，页面已切换到剩余任务或空状态。"
                    : ""
                }`,
                `Cleared ${clearResult.cleared} release-check test ${clearResult.cleared === 1 ? "task" : "tasks"}${
                  clearResult.keptRunning > 0
                    ? `; ${clearResult.keptRunning} running test ${clearResult.keptRunning === 1 ? "task" : "tasks"} kept`
                    : ""
                }. ${
                  clearResult.selectedCleared
                    ? "The selected test task was removed; the view moved to a remaining task or the empty state."
                    : ""
                }`.trim()
              )}
            </p>
          )}
          {clearError !== "" && (
            <div className="dh-clear-error-wrap">
              <p className="dh-clear-error" role="status">
                {clearError}
              </p>
              {props.onClearTestTasks !== undefined && (
                <button
                  type="button"
                  className="dh-link"
                  data-lf-clear-test-retry="true"
                  disabled={clearBusy}
                  onClick={() => props.onClearTestTasks?.()}
                >
                  {tr("重试", "Retry")}
                </button>
              )}
            </div>
          )}
        </div>
      )}
      {tasksState === "failed" && (
        <div className="dh-tasks-error" data-lf-tasks-error="true" role="alert">
          <p className="dh-tasks-error-title">
            {remote
              ? C.remoteTasksFailed
              : tr("任务列表读取失败", "Could not read the task list")}
          </p>
          {tasksReadDetail !== "" && (
            <p className="dh-clear-error" data-lf-tasks-error-detail="true">
              {tasksReadDetail}
            </p>
          )}
          {tasks.length > 0 && (
            <p className="dh-tasks-stale">
              {tr("下面显示的是上次读取到的任务。", "Showing the tasks from the last successful read.")}
            </p>
          )}
          {props.onRetryTasks !== undefined && (
            <button type="button" className="dh-btn" data-lf-tasks-retry="true" onClick={props.onRetryTasks}>
              {tr("重试", "Retry")}
            </button>
          )}
        </div>
      )}
      {tasksState === "connecting" && tasks.length === 0 ? (
        <p className="dh-tasks-empty" data-lf-tasks-loading="true">
          {tr("正在读取任务…", "Reading tasks…")}
        </p>
      ) : tasks.length === 0 ? (
        tasksState === "failed" ? null : (
          <p className="dh-tasks-empty" data-lf-recent-empty="true">
            {remote
              ? tr("这台电脑上还没有任务。", "No tasks on this computer yet.")
              : connectedIdle
                ? tr("还没有任务。AI 开始工作后，任务会显示在这里。", "No tasks yet. Tasks appear here once the AI starts working.")
                : tr("还没有任务。连接 AI 后，它做的事会显示在这里。", "No tasks yet. Connect an AI and the work it does will appear here.")}
          </p>
        )
      ) : (
        <ul className="dh-task-list" data-lf-recent-list="true">
          {tasks.slice(0, 40).map((task) => {
            const failed = task.state === "running" && desktopTaskHasFailure(task);
            const state = taskStateLabel(task, locale, { globalPaused: listPaused, failed });
            const on = selectedTask !== null && task.id === selectedTask.id;
            const recordCount = remote ? 0 : (recordCounts[task.id] ?? 0);
            return (
              <li key={task.id}>
                <button
                  type="button"
                  className={"dh-task" + (on ? " on" : "")}
                  data-lf-recent-task={task.id}
                  data-lf-recent-state={task.state}
                  data-lf-recent-tone={state.tone}
                  data-lf-recent-has-failure={failed ? "true" : undefined}
                  aria-current={on ? "true" : undefined}
                  onClick={() => props.onSelectTask(task.id)}
                >
                  <span className="dh-task-title">{task.title || C.untitledTask}</span>
                  <span className="dh-task-meta">
                    <i className={"dh-dot is-" + state.tone} aria-hidden="true" />
                    {state.label} · {recentTaskMeta(task, nowMs, locale)}
                    {isTestTask(task) && (
                      <span className="dh-task-tag" data-lf-test-task-tag="true">
                        {tr("测试", "Test")}
                      </span>
                    )}
                    {recordCount > 0 && (
                      <span className="dh-task-record" data-lf-task-record-count={recordCount}>
                        {tr(`档案 ${recordCount}`, `${recordCount} ${recordCount === 1 ? "record" : "records"}`)}
                      </span>
                    )}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
      {tasks.length > 0 && (
        <p className="dh-tasks-foot">
          {tr("点一条任务回看记录。", "Pick a task to review its record.")}
        </p>
      )}
    </aside>
  );

  if (selectedTask === null || selectedView === null) {
    const noTasks = tasks.length === 0;
    const readFailed = tasksState === "failed";
    const reading = tasksState === "connecting";
    return (
      <main className="dh-home" id="main" tabIndex={-1} data-lf-main="true" data-lf-home="true" data-lf-home-idle="true">
        {recentColumn}
        <div className="dh-thread-wrap">
          <section
            className="dh-connect"
            data-lf-home-empty="true"
            data-lf-home-error={readFailed && noTasks ? "true" : undefined}
            data-lf-home-connected={connectedIdle ? "true" : undefined}
            aria-labelledby="dh-connect-title"
          >
            {readFailed && noTasks ? (
              <>
                <p className="dh-eyebrow">{tr("工作台", "Workbench")}</p>
                <h1 id="dh-connect-title">
                  {remote
                    ? C.remoteTasksFailed
                    : tr("任务列表读取失败", "Could not read the task list")}
                </h1>
                <p className="dh-lede">
                  {remote
                    ? tr(
                        "页面没能从目标机器读到任务列表；这不代表没有任务。",
                        "The page could not read the task list from the target machine; this does not mean there are no tasks."
                      )
                    : tr(
                        "页面没能从本机服务读到任务列表；这不代表没有任务。",
                        "The page could not read the task list from the local service; this does not mean there are no tasks."
                      )}
                </p>
                {tasksReadDetail !== "" && (
                  <p className="dh-failure" data-lf-tasks-error-detail="true">
                    {tasksReadDetail}
                  </p>
                )}
                <div className="dh-connect-actions">
                  {props.onRetryTasks !== undefined && (
                    <button type="button" className="dh-btn ink" data-lf-tasks-retry="true" onClick={props.onRetryTasks}>
                      {tr("重试", "Retry")}
                    </button>
                  )}
                  {!remote && (
                    <button type="button" className="dh-btn" data-lf-home-tools="true" onClick={props.onOpenTools}>
                      {tr("本机工具", "Local tools")}
                    </button>
                  )}
                </div>
                <p className="dh-note">
                  {remote
                    ? C.remoteTasksFailedHint
                    : tr(
                        "如果重试仍然失败，本机服务可能正在重启；稍等片刻再试。",
                        "If Retry still fails, the local service may be restarting; wait a moment and try again."
                      )}
                </p>
              </>
            ) : reading && noTasks ? (
              <>
                <p className="dh-eyebrow">{tr("工作台", "Workbench")}</p>
                <h1 id="dh-connect-title">
                  {remote
                    ? C.remoteTasksLoading
                    : tr("正在读取任务…", "Reading tasks…")}
                </h1>
                <p className="dh-lede">
                  {remote
                    ? tr("正在向目标机器读取任务列表，请稍等。", "Reading the task list from the target machine; one moment.")
                    : tr("正在向本机服务读取任务列表，请稍等。", "Reading the task list from the local service; one moment.")}
                </p>
              </>
            ) : noTasks ? (
              connectedIdle ? (
                <>
                  <p className="dh-eyebrow">{tr("工作台", "Workbench")}</p>
                  <h1 id="dh-connect-title">{tr("AI 已连接，当前没有任务", "AI connected, no task right now")}</h1>
                  <p className="dh-lede">
                    {tr(
                      "AI 已经连上这台电脑；它开始工作后，任务会显示在这里。",
                      "An AI is connected to this computer; tasks appear here once it starts working."
                    )}
                  </p>
                  <div className="dh-connect-actions">
                    <button type="button" className="dh-btn ink" data-lf-home-tools="true" onClick={props.onOpenTools}>
                      {tr("本机工具", "Local tools")}
                    </button>
                    <button type="button" className="dh-btn" data-lf-home-connect="true" onClick={props.onOpenAccess}>
                      {tr("查看 AI 接入", "View AI access")}
                    </button>
                  </div>
                </>
              ) : remote ? (
                <>
                  <p className="dh-eyebrow">{tr("工作台 · 只读观察", "Workbench · Read-only")}</p>
                  <h1 id="dh-connect-title">{tr("这台电脑上没有 AI 任务", "No AI task on this computer")}</h1>
                  <p className="dh-lede">
                    {tr(
                      `这是群组里另一台电脑上的工作台。它开始工作后，任务会显示在这里；要停止或恢复 AI，请在那台电脑上${trayStopOrResume(tr)}。`,
                      `This is the workbench of another computer in the group. Tasks appear here once it starts working; to stop or resume the AI on that computer, ${trayStopOrResume(tr)}.`
                    )}
                  </p>
                </>
              ) : (
              <>
                <p className="dh-eyebrow">{tr("开始使用", "Getting started")}</p>
                <h1 id="dh-connect-title">{tr("让 AI 可以操作这台电脑", "Let AI work on this computer")}</h1>
                <p className="dh-lede">
                  {tr(
                    `点「连接 AI」，把连接码发给 AI，它就能查看和操作这台电脑。不用填地址或密码。随时可以停止 AI：${trayStop(tr)}。`,
                    `Click Connect AI, send the code to the AI, and it can view and operate this computer. No addresses or passwords to fill in. You can stop the AI at any time: ${trayStop(tr)}.`
                  )}
                </p>
                <div className="dh-connect-actions">
                  <button type="button" className="dh-btn ink" data-lf-home-connect="true" onClick={props.onOpenAccess}>
                    {tr("连接 AI", "Connect AI")}
                  </button>
                  {!props.remote && (
                    <button type="button" className="dh-btn" data-lf-home-tools="true" onClick={props.onOpenTools}>
                      {tr("本机工具", "Local tools")}
                    </button>
                  )}
                </div>
                <p className="dh-note">
                  {tr(
                    "只用这台电脑不需要登录或群组；以后可以在「设置 → 设备与群组」创建或加入群组。",
                    "Using this computer alone needs no sign-in or group; create or join one later in Settings → Devices & groups."
                  )}
                </p>
              </>
              )
            ) : (
              <>
                <p className="dh-eyebrow">{tr("工作台", "Workbench")}</p>
                <h1 id="dh-connect-title">{tr("当前没有 AI 任务", "No AI task right now")}</h1>
                <p className="dh-lede">
                  {tr(
                    "没有任务正在运行。最近的任务在左侧；点一条可以回看它的记录。",
                    "Nothing is running. Recent tasks are on the left; pick one to review its record."
                  )}
                </p>
                <div className="dh-connect-actions">
                  <button type="button" className="dh-btn ink" data-lf-home-connect="true" onClick={props.onOpenAccess}>
                    {tr("连接 AI", "Connect AI")}
                  </button>
                  {!props.remote && (
                    <button type="button" className="dh-btn" data-lf-home-tools="true" onClick={props.onOpenTools}>
                      {tr("本机工具", "Local tools")}
                    </button>
                  )}
                </div>
              </>
            )}
          </section>
        </div>
      </main>
    );
  }

  const failed = selectedTask.state === "running" && desktopTaskHasFailure(selectedTask);
  const state = taskStateLabel(selectedTask, locale, { globalPaused: listPaused, failed });
  const origin = taskOriginLabel(selectedTask, locale, remote, props.machineName);
  const started = formatClock(selectedTask.startedAtMs);
  const plan = selectedView.hasPlan ? selectedView.steps : [];
  const progress = selectedView.progress;
  const pausedStep = entries.some((entry) => entry.state === "running") && paused;
  const savePrefill =
    selectedTask !== null
      ? prefillRecordForm({
          title: selectedTask.title,
          scenario: tr(
            `在任务「${selectedTask.title}」中完成的工作（结果：${state.label}）。`,
            `Work done in task "${selectedTask.title}" (outcome: ${state.label}).`
          ),
          steps: selectedTask.plan ?? []
        })
      : null;
  const relatedFailureCopy = relatedError !== null ? failureCopy(relatedError, tr) : null;
  const saveFailureCopy = saveError !== null ? failureCopy(saveError, tr) : null;
  const saveErrorNode =
    saveFailureCopy !== null ? (
      <div className="dh-save-error" role="alert" data-lf-save-record-error="true">
        <p className="dh-failure">{saveFailureCopy.text}</p>
        <p className="dh-related-next">
          {tr("下一步：", "Next: ")}
          {saveFailureCopy.next}
        </p>
      </div>
    ) : null;

  return (
    <main className="dh-home" id="main" tabIndex={-1} data-lf-main="true" data-lf-home="true">
      {recentColumn}
      <div className="dh-thread-wrap">
        <section
          className="dh-thread"
          data-lf-thread="true"
          data-lf-thread-task={selectedTask.id}
          data-lf-thread-state={selectedTask.state}
          data-lf-thread-history={history ? "true" : undefined}
          data-lf-thread-paused={paused && !history ? "true" : undefined}
          data-lf-thread-has-failure={failed ? "true" : undefined}
          data-lf-thread-disconnected={disconnected ? "true" : undefined}
          aria-labelledby="dh-thread-title"
        >
          <div className="dh-thread-top">
            <p className="dh-eyebrow" data-lf-thread-eyebrow="true">
              {history ? tr("历史任务", "Past task") : tr("AI 任务", "AI task")}
            </p>
            {others > 0 && (
              <button
                type="button"
                className="dh-others"
                data-lf-home-others={String(others)}
                title={tr("查看另一个正在运行的任务", "View another running task")}
                onClick={() => {
                  const next = otherTasks[0];
                  if (next !== undefined) props.onSelectTask(next.id);
                }}
              >
                {tr(`另外 ${others} 个任务在运行`, `${others} other ${others === 1 ? "task" : "tasks"} running`)}
              </button>
            )}
          </div>
          <div className="dh-title-row">
            <h1 id="dh-thread-title" data-lf-thread-title="true">
              {selectedTask.title || C.untitledTask}
            </h1>
            <span className={"dh-state is-" + state.tone} data-lf-thread-state-tag={state.tone}>
              <i className={"dh-dot is-" + state.tone} aria-hidden="true" />
              {state.label}
            </span>
          </div>
          <p className="dh-meta" data-lf-thread-meta="true">
            <span>{origin}</span>
            {started !== null && (
              <>
                <span aria-hidden="true">·</span>
                <span>
                  {tr(`${started} 开始`, `started ${started}`)}
                </span>
              </>
            )}
            {history && selectedTask.endedAtMs !== null && formatClock(selectedTask.endedAtMs) !== null && (
              <>
                <span aria-hidden="true">·</span>
                <span>{tr(`${formatClock(selectedTask.endedAtMs)} 结束`, `ended ${formatClock(selectedTask.endedAtMs)}`)}</span>
              </>
            )}
          </p>
          <p className="dh-readonly" data-lf-readonly-note="true">
            <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
              <rect x="5" y="11" width="14" height="10" rx="2" />
              <path d="M8 11V8a4 4 0 0 1 8 0v3" />
            </svg>
            {history
              ? tr("只读记录；任务已结束。", "Read-only record; the task has ended.")
              : remote
                ? tr(
                    `这是群组里另一台电脑上的任务，只能只读查看。要停止或恢复 AI，请在那台电脑上${trayStopOrResume(tr)}。`,
                    `This task is on another computer in the group; it is read-only here. To stop or resume the AI on that computer, ${trayStopOrResume(tr)}.`
                  )
                : tr(
                    `只读查看；继续对话请回到你的 AI 应用（如 DSH）。停止 AI：${trayStop(tr)}。`,
                    `Read-only; continue in your AI app (for example DSH). To stop the AI: ${trayStop(tr)}.`
                  )}
          </p>

          {!props.feedLive && feedEverLive && (
            <div className="dh-banner is-reconnect" role="status" data-lf-home-reconnect="true">
              <strong>{tr("实时连接中断 · 正在重连", "Live connection lost · Reconnecting")}</strong>
              <span>
                {tr(
                  "下面显示的是断开前的内容；重连后会自动刷新。",
                  "Below is the content from before the connection dropped; it refreshes after reconnecting."
                )}
              </span>
            </div>
          )}
          {!props.feedLive && !feedEverLive && props.feedConnecting === false && (
            <div className="dh-banner is-reconnect" role="status" data-lf-home-feed-pending="true">
              <strong>
                {tr("实时连接尚未建立 · 正在重试", "Live connection not established · Retrying")}
              </strong>
              <span>
                {tr(
                  "下面显示的是任务记录；实时更新连上后会自动刷新。",
                  "Below is the task record; it refreshes once the live connection opens."
                )}
              </span>
            </div>
          )}
          {disconnected && (
            <div className="dh-banner is-warn" role="status" data-lf-home-disconnected="true">
              <strong>{tr("AI 已断开", "AI disconnected")}</strong>
              <span>
                {tr(
                  "AI 客户端已断开；下面显示的是断开前的内容，重连后会自动继续更新。",
                  "The AI client disconnected; this is the content from before it dropped, and it updates after reconnecting."
                )}
              </span>
            </div>
          )}
          {paused && !history && (
            <div className="dh-banner is-pause" role="status" data-lf-home-paused="true">
              <strong>{tr("AI 已暂停", "AI paused")}</strong>
              <span>
                {tr(
                  "暂停期间不会执行新的动作；在途调用已取消，已完成的结果保留。",
                  "No new actions run while paused; in-flight calls were cancelled and completed results are kept."
                )}
              </span>
              <span className="dh-banner-how">
                {remote
                  ? tr(
                      `要恢复，请在那台电脑上${trayResume(tr)}`,
                      `To resume on that computer, ${trayResume(tr)}`
                    )
                  : tr(`恢复 AI：${trayResume(tr)}`, `Resume AI: ${trayResume(tr)}`)}
              </span>
            </div>
          )}

          {showLiveDisplay && selectedTask !== null && (
            <DLiveDisplay
              task={selectedTask}
              view={selectedView}
              observation={observation}
              paused={paused}
              disconnected={disconnected}
              feedLive={remote ? true : props.feedLive}
              remote={remote}
            />
          )}

          {plan.length > 0 && (
            <section className="dh-plan" data-lf-thread-plan="true" aria-label={tr("计划", "Plan")}>
              <div className="dh-plan-head">
                <strong>{tr("计划", "Plan")}</strong>
                {progress !== null && (
                  <span data-lf-thread-plan-progress="true">
                    {tr(`${progress.done} / ${progress.total} 已完成`, `${progress.done} / ${progress.total} done`)}
                  </span>
                )}
              </div>
              <ol className="dh-plan-grid">
                {plan.map((step) => {
                  const done = step.state === "done";
                  const active = step.state === "active" || step.state === "waiting";
                  const failed = step.state === "failed";
                  const cls = done ? "done" : failed ? "failed" : active ? (paused ? "paused" : "active") : "todo";
                  return (
                    <li key={step.index} className={"dh-plan-item " + cls} data-lf-thread-step={step.index} data-lf-thread-step-state={step.state}>
                      <span className="pmark" aria-hidden="true">
                        {done ? DONE_MARK : failed ? FAIL_MARK : ""}
                      </span>
                      <span>{step.title}</span>
                    </li>
                  );
                })}
              </ol>
            </section>
          )}

          <section className="dh-related" data-lf-related-section="true" aria-label={tr("操作档案", "Operation records")}>
            {remote ? (
              <p className="dh-related-remote" data-lf-related-remote="true">
                {tr(
                  "操作档案只保存在执行这台任务的电脑上；远程机器的档案请在它自己的本机页面查看。这里不会读取远程档案。",
                  "Operation records live only on the computer that ran this task; view that machine's records on its own local page. Nothing is fetched from the remote machine here."
                )}
              </p>
            ) : (
              <>
                {relatedState === "loading" && (
                  <p className="dh-related-note" data-lf-related-loading="true">
                    {tr("正在读取相关操作档案…", "Reading related operation records…")}
                  </p>
                )}
                {relatedState === "failed" && relatedFailureCopy !== null && relatedError !== null && (
                  <div className="dh-related-failure" role="alert" data-lf-related-failure={relatedFailureCopy.code ?? relatedError.kind}>
                    <p className="dh-failure">{relatedFailureCopy.text}</p>
                    <p className="dh-related-next">
                      {tr("下一步：", "Next: ")}
                      {relatedFailureCopy.next}
                    </p>
                    {props.onRetryRelated !== undefined && (
                      <button type="button" className="dh-link" data-lf-related-retry="true" onClick={props.onRetryRelated}>
                        {tr("重试", "Retry")}
                      </button>
                    )}
                  </div>
                )}
                {relatedRecords.length > 0 && (
                  <RelatedRecordsChips records={relatedRecords} onOpen={(id) => props.onOpenRecord?.(id)} tr={tr} />
                )}
                {props.onSaveRecord !== undefined && (
                  <div className="dh-related-actions">
                    <button type="button" className="dh-btn" data-lf-save-record-open="true" onClick={openSaveRecord}>
                      {relatedRecords.length > 0
                        ? tr("再存一条", "Save another")
                        : tr("保存为操作档案", "Save as operation record")}
                    </button>
                    {savedRecord !== null && (
                      <p className="dh-record-saved" role="status" data-lf-record-saved="true">
                        <span>{tr(`已保存为操作档案：${savedRecord.title}`, `Saved as operation record: ${savedRecord.title}`)}</span>
                        <button
                          type="button"
                          className="dh-link"
                          data-lf-record-saved-open="true"
                          onClick={() => props.onOpenRecord?.(savedRecord.id)}
                        >
                          {tr("查看档案", "View record")}
                        </button>
                      </p>
                    )}
                  </div>
                )}
              </>
            )}
          </section>

          <div className="dh-activity-head">
            <span>{tr("活动", "Activity")}</span>
            {entries.length > 0 && <span className="n">{tr(`${entries.length} 条记录`, `${entries.length} entries`)}</span>}
          </div>
          {detailState === "failed" && (
            <div className="dh-failure dh-read-error" role="alert" data-lf-thread-read-error="true">
              <strong>{tr("活动记录读取失败", "Could not read the activity record")}</strong>
              {detailError !== "" && (
                <span data-lf-thread-read-detail="true">
                  {detailError}
                  {entries.length > 0
                    ? tr("；下面显示的是已收到的事件。", "; showing the events received so far.")
                    : ""}
                </span>
              )}
              {props.onRetryDetail !== undefined && (
                <button type="button" className="dh-link" data-lf-thread-retry="true" onClick={props.onRetryDetail}>
                  {tr("重试", "Retry")}
                </button>
              )}
            </div>
          )}
          {entries.length === 0 ? (
            detailState === "failed" ? null : detailState === "loading" ? (
              <p className="dh-empty-activity" data-lf-thread-quiet="true" data-lf-thread-loading="true">
                {tr("正在读取活动记录…", "Reading the activity record…")}
              </p>
            ) : (
              <p className="dh-empty-activity" data-lf-thread-quiet="true">
                {tr("还没有活动记录。", "No activity recorded yet.")}
              </p>
            )
          ) : (
            <ol className="dh-entries" data-lf-thread-entries="true">
              {entries.map((entry) => {
                const open = expanded[entry.key] === true;
                const showArgs = entry.argsSummary !== "" && !entry.frameOnly;
                const argsLong = entry.argsSummary.length > 120;
                const output = entry.output !== null ? outputLines(entry.output.text, open) : null;
                const outputLong = entry.output !== null && (entry.output.text.split(/\r?\n/).length > 6 || entry.output.text.length > 520);
                const stateWord = entryStateWord(entry.state, tr);
                const metaParts: string[] = [];
                if (entry.state === "running" && entry.elapsedMs !== null) {
                  const elapsed = formatDuration(entry.elapsedMs);
                  if (elapsed !== null) metaParts.push(elapsed);
                } else if (entry.durationMs !== null) {
                  const duration = formatDuration(entry.durationMs);
                  if (duration !== null) metaParts.push(duration);
                }
                if (stateWord !== null) metaParts.push(stateWord);
                const clock = formatClock(entry.startedAtMs, entry.state === "done" || entry.state === "failed" || entry.state === "cancelled");
                if (clock !== null) metaParts.push(clock);
                const cancelled = entry.state === "cancelled";
                const failed = entry.state === "failed" || entry.state === "denied" || entry.state === "refused" || entry.state === "expired";
                return (
                  <li
                    key={entry.key}
                    className={"dh-entry is-" + entry.state}
                    data-lf-thread-entry={entry.trace ?? entry.key}
                    data-lf-thread-entry-state={entry.state}
                  >
                    <span className={"dh-mark is-" + entry.state} aria-hidden="true">
                      {entryMark(entry.state)}
                    </span>
                    <div className="dh-entry-main">
                      <div className="dh-entry-head">
                        <span className="dh-tool">{entry.tool}</span>
                        <span className="dh-entry-title">{entry.title}</span>
                        {metaParts.length > 0 && <span className="dh-entry-meta">{metaParts.join(" · ")}</span>}
                      </div>
                      {showArgs && (
                        <div className="dh-entry-detail" data-lf-thread-args={entry.trace ?? entry.key}>
                          <code>{clampArgs(entry.argsSummary, open)}</code>
                          {argsLong && (
                            <button type="button" className="dh-link" data-lf-thread-expand-args={entry.trace ?? entry.key} onClick={() => toggle(entry.key)}>
                              {open ? tr("收起参数", "Show less") : tr("展开参数", "Show arguments")}
                            </button>
                          )}
                        </div>
                      )}
                      {entry.attachment !== null && (
                        <div className="dh-attach" data-lf-thread-attachment={entry.trace ?? entry.key}>
                          <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
                            <path d="M21 12.5l-8.6 8.6a5 5 0 0 1-7.1-7.1l9-9a3.4 3.4 0 0 1 4.8 4.8l-8.7 8.7a1.8 1.8 0 0 1-2.6-2.6l7.8-7.8" strokeLinecap="round" strokeLinejoin="round" />
                          </svg>
                          <span>{tr("文件", "File")}</span>
                          <code>{entry.attachment}</code>
                        </div>
                      )}
                      {failed && entry.failureText !== null && (
                        <p className="dh-failure" data-lf-thread-failure={entry.trace ?? entry.key}>
                          {entry.failureText}
                          {entry.failureCode !== null && (
                            <span className="dh-failure-code" data-lf-thread-failure-code={entry.trace ?? entry.key}>
                              {tr(`（错误码：${entry.failureCode}）`, ` (code: ${entry.failureCode})`)}
                            </span>
                          )}
                        </p>
                      )}
                      {cancelled && (
                        <p className="dh-cancel-note" data-lf-thread-cancelled={entry.trace ?? entry.key}>
                          {tr("被暂停中断；已完成的步骤保留，不补造结果。", "Interrupted by the pause; completed steps are kept and no result is invented.")}
                        </p>
                      )}
                      {entry.state === "running" && (
                        <div className="dh-progress" role="progressbar" aria-label={tr("调用进行中", "Call in progress")}>
                          <i />
                        </div>
                      )}
                      {entry.state === "waiting" && (
                        <p className="dh-wait-note" data-lf-thread-waiting={entry.trace ?? entry.key}>
                          {tr(
                            "这一步需要你确认；此版本没有逐次确认，因此没有执行。",
                            "This step needs your confirmation; this build has no per-call confirmation, so it did not run."
                          )}
                        </p>
                      )}
                      {entry.image !== null && (
                        <div className="dh-shot" data-lf-thread-shot={entry.trace ?? entry.key}>
                          <ThreadImageButton
                            entry={entry}
                            alt={tr("截图", "Screenshot")}
                            onOpen={(src, alt, opener) => {
                              imageOpenerRef.current = opener;
                              setImageOpen({ src, alt });
                            }}
                          />
                        </div>
                      )}
                      {output !== null && (
                        <div className="dh-output" data-lf-thread-output={entry.trace ?? entry.key}>
                          <pre>{output.shown}</pre>
                          {(output.clipped || outputLong) && (
                            <button type="button" className="dh-link" data-lf-thread-expand-output={entry.trace ?? entry.key} onClick={() => toggle(entry.key)}>
                              {open ? tr("收起输出", "Show less") : tr("展开输出", "Show full output")}
                            </button>
                          )}
                          {entry.output !== null && entry.output.truncated && (
                            <span className="dh-output-note">{tr("输出已按上限截断。", "Output was truncated at the observation limit.")}</span>
                          )}
                        </div>
                      )}
                    </div>
                  </li>
                );
              })}
            </ol>
          )}
          {pausedStep && (
            <p className="dh-paused-foot" data-lf-thread-paused-note="true">
              {tr("在途调用已取消；暂停期间不会执行新的动作。", "In-flight calls were cancelled; no new actions run while paused.")}
            </p>
          )}

          <footer className="dh-thread-foot">
            {!props.remote && (
              <button type="button" className="dh-btn" data-lf-home-tools="true" onClick={props.onOpenTools}>
                <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
                  <rect x="3.5" y="4.5" width="17" height="15" rx="2.5" />
                  <path d="M7 9.5l3 2.5-3 2.5M12.5 14.5H17" strokeLinecap="round" strokeLinejoin="round" />
                </svg>
                {tr("本机工具", "Local tools")}
              </button>
            )}
          </footer>
        </section>
      </div>
      {saveOpen !== null && selectedTask !== null && savePrefill !== null && props.onSaveRecord !== undefined && (
        <Modal title={tr("保存为操作档案", "Save as operation record")} onClose={closeSaveRecord}>
          <SaveAsRecordForm
            key={selectedTask.id}
            prefill={savePrefill}
            submitLabel={tr("保存为操作档案", "Save as operation record")}
            busy={saveBusy}
            error={saveErrorNode}
            onCreate={submitSaveRecord}
            onCancel={closeSaveRecord}
            tr={tr}
          />
        </Modal>
      )}
      {imageOpen !== null && (
        <div className="dh-img-backdrop" onClick={() => setImageOpen(null)}>
          <div
            className="dh-img-modal"
            ref={imageModalRef}
            role="dialog"
            aria-modal="true"
            aria-label={tr("截图大图", "Screenshot")}
            data-lf-thread-image-large="true"
            onClick={(event) => event.stopPropagation()}
          >
            <img src={imageOpen.src} alt={imageOpen.alt} />
            <button type="button" className="dh-btn" onClick={() => setImageOpen(null)} autoFocus>
              {tr("关闭", "Close")}
            </button>
          </div>
        </div>
      )}
    </main>
  );
}

export default DHome;
