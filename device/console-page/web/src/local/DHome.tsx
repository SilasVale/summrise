/**
 * The 2026-12-27 workbench home: a recent-tasks column and ONE read-only task thread.
 *
 * The thread answers three questions — what the AI is doing, whether the operator can stop it,
 * and what just happened. Every entry comes from existing records (calls, observation frames,
 * args, reasons); no user-prompt bubble is fabricated because the protocol records no prompt,
 * and a call without a frame has no invented output. The page stays read-only: there is no
 * pause/approval/takeover/end/retry control here; stopping/resuming is the desktop tray
 * (Stop/Resume AI Work) or `scripts/operator-stop`. `展开实时画面` opens the existing 2.2.14
 * read-only workbench as an overlay (rendered by LocalApp), default hidden.
 */
import { useEffect, useState } from "react";
import { useLocale, useTr } from "./locale";
import { useAiCopy } from "./localAiCopy";
import type { AiTask, AiTaskView } from "./localAiModel";
import type { ObserveState } from "./observeState";
import {
  formatClock,
  formatDuration,
  otherRunningCount,
  recentTaskMeta,
  taskIdForCopy,
  taskOriginLabel,
  taskStateLabel,
  threadEntries,
  type ThreadEntry
} from "./dHomeModel";
import { copyText } from "./clipboard";

export type DHomeProps = {
  machineName: string;
  /** All known tasks newest first (local device tasks, or the read-only group list on a remote machine). */
  tasks: readonly AiTask[];
  selectedTask: AiTask | null;
  selectedView: AiTaskView | null;
  onSelectTask: (id: string) => void;
  observation: ObserveState;
  feedLive: boolean;
  operatorPaused: boolean;
  remote: boolean;
  nowMs: number;
  /** Open 设置 → AI 接入 (the empty/connect CTA). */
  onOpenAccess: () => void;
  /** Open the `展开实时画面` overlay that mounts the existing 2.2.14 read-only workbench. */
  onOpenLive: () => void;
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

function ThreadImageButton(props: { entry: ThreadEntry; alt: string; onOpen: (src: string, alt: string) => void }) {
  const image = props.entry.image;
  if (image === null) return null;
  const src = `data:${image.mime};base64,${image.data}`;
  return (
    <button
      type="button"
      className="dh-thumb"
      data-lf-thread-image={props.entry.trace ?? props.entry.key}
      onClick={() => props.onOpen(src, props.alt)}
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
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [imageOpen, setImageOpen] = useState<{ src: string; alt: string } | null>(null);
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">("idle");
  useEffect(() => {
    setExpanded({});
    setImageOpen(null);
    setCopyState("idle");
  }, [selectedTask?.id]);
  useEffect(() => {
    if (imageOpen === null) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setImageOpen(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [imageOpen]);

  const others = otherRunningCount(tasks, selectedTask?.id ?? null);
  const paused = props.operatorPaused || (selectedTask !== null && selectedTask.paused);
  const history = selectedTask !== null && selectedTask.state !== "running" && selectedTask.state !== "handed_over";
  const entries = threadEntries({ task: selectedTask, view: selectedView, observation });
  const disconnected = selectedTask !== null && selectedTask.state === "running" && selectedTask.aiDetached;

  const toggle = (key: string) => setExpanded((current) => ({ ...current, [key]: !current[key] }));
  const copyTaskId = async () => {
    const id = taskIdForCopy(selectedTask);
    if (id === "") return;
    const ok = await copyText(id);
    setCopyState(ok ? "copied" : "failed");
  };

  const recentColumn = (
    <aside className="dh-tasks" data-lf-recent-tasks="true" aria-label={tr("最近任务", "Recent tasks")}>
      <div className="dh-tasks-head">
        <span>{tr("任务", "Tasks")}</span>
        <span className="n">{tr(`${tasks.length} 条`, `${tasks.length} total`)}</span>
      </div>
      {tasks.length === 0 ? (
        <p className="dh-tasks-empty" data-lf-recent-empty="true">
          {tr("还没有任务。AI 客户端通过 MCP 发起任务后，会出现在这里。", "No tasks yet. Tasks started by an AI client over MCP appear here.")}
        </p>
      ) : (
        <ul className="dh-task-list" data-lf-recent-list="true">
          {tasks.slice(0, 40).map((task) => {
            const state = taskStateLabel(task, locale);
            const on = selectedTask !== null && task.id === selectedTask.id;
            return (
              <li key={task.id}>
                <button
                  type="button"
                  className={"dh-task" + (on ? " on" : "")}
                  data-lf-recent-task={task.id}
                  data-lf-recent-state={task.state}
                  data-lf-recent-tone={state.tone}
                  aria-current={on ? "true" : undefined}
                  onClick={() => props.onSelectTask(task.id)}
                >
                  <span className="dh-task-title">{task.title || C.untitledTask}</span>
                  <span className="dh-task-meta">
                    <i className={"dh-dot is-" + state.tone} aria-hidden="true" />
                    {state.label} · {recentTaskMeta(task, nowMs, locale)}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
      <p className="dh-tasks-foot">
        {tr("任务由 DSH 发起，这里只读展示。", "Tasks are started by DSH; this page shows them read-only.")}
        <br />
        {tr("点一条任务可以回看它的记录。", "Pick a task to review its record.")}
      </p>
    </aside>
  );

  if (selectedTask === null || selectedView === null) {
    const noTasks = tasks.length === 0;
    return (
      <main className="dh-home" id="main" tabIndex={-1} data-lf-main="true" data-lf-home="true" data-lf-home-idle="true">
        {recentColumn}
        <div className="dh-thread-wrap">
          <section className="dh-connect" data-lf-home-empty="true" aria-labelledby="dh-connect-title">
            {noTasks ? (
              <>
                <p className="dh-eyebrow">{tr("开始使用 · 本机已就绪", "Getting started · this machine is ready")}</p>
                <h1 id="dh-connect-title">{tr("让 AI 可以操作这台电脑", "Let AI work on this computer")}</h1>
                <p className="dh-lede">
                  {tr(
                    "本机 AI 直接连接；也可以邀请别的 AI 客户端接入。MCP 仍在底层，但不需要手动填写端点和令牌。你始终可以在这台机器上停止 AI。",
                    "Connect the local AI directly, or invite another AI client. MCP is still underneath, but you do not have to fill in endpoints and tokens by hand. You can always stop the AI on this machine."
                  )}
                </p>
                <div className="dh-connect-actions">
                  <button type="button" className="dh-btn ink" data-lf-home-connect="true" onClick={props.onOpenAccess}>
                    {tr("查看接入方式", "Connect an AI client")}
                  </button>
                  <button type="button" className="dh-btn" data-lf-home-live="true" onClick={props.onOpenLive}>
                    {tr("展开实时画面", "Open live view")}
                  </button>
                </div>
                <p className="dh-note">
                  {tr(
                    "只用本机，不需要登录；之后可以在「设置 → 设备与群组」创建或加入群组。",
                    "This machine alone needs no sign-in; create or join a group later in Settings → Devices & groups."
                  )}
                </p>
              </>
            ) : (
              <>
                <p className="dh-eyebrow">{tr("工作台", "Workbench")}</p>
                <h1 id="dh-connect-title">{tr("当前没有 AI 任务", "No AI task right now")}</h1>
                <p className="dh-lede">
                  {tr(
                    "没有任务正在运行。最近的任务在左侧；点一条可以回看它的只读记录。",
                    "Nothing is running. Recent tasks are on the left; pick one to review its read-only record."
                  )}
                </p>
                <div className="dh-connect-actions">
                  <button type="button" className="dh-btn ink" data-lf-home-connect="true" onClick={props.onOpenAccess}>
                    {tr("查看接入方式", "Connect an AI client")}
                  </button>
                  <button type="button" className="dh-btn" data-lf-home-live="true" onClick={props.onOpenLive}>
                    {tr("展开实时画面", "Open live view")}
                  </button>
                </div>
              </>
            )}
          </section>
        </div>
      </main>
    );
  }

  const state = taskStateLabel(selectedTask, locale);
  const origin = taskOriginLabel(selectedTask, locale, remote, props.machineName);
  const started = formatClock(selectedTask.startedAtMs);
  const plan = selectedView.hasPlan ? selectedView.steps : [];
  const progress = selectedView.progress;
  const pausedStep = entries.some((entry) => entry.state === "running") && paused;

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
          data-lf-thread-disconnected={disconnected ? "true" : undefined}
          aria-labelledby="dh-thread-title"
        >
          <div className="dh-thread-top">
            <p className="dh-eyebrow" data-lf-thread-eyebrow="true">
              {history
                ? tr("历史任务 · 只读", "Past task · Read-only record")
                : tr("AI 任务 · 只读记录", "AI task · Read-only record")}
            </p>
            {others > 0 && (
              <span className="dh-others" data-lf-home-others={String(others)}>
                {tr(`另外 ${others} 个任务在运行`, `${others} other ${others === 1 ? "task" : "tasks"} running`)}
              </span>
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
            {remote
              ? tr(
                  "群组里的 AI 任务只读观察；暂停与恢复只在任务所在机器的本机页面、桌面托盘或 CLI 操作。",
                  "Group tasks are observed read-only; pause and resume happen only on the task machine's local page, desktop tray or CLI."
                )
              : tr(
                  "只读记录，输入与对话仍在 DSH 中 · 停止 AI：桌面托盘 Stop AI Work（或 scripts/operator-stop）",
                  "Read-only record — input and conversation stay in DSH · Stop AI: desktop tray Stop AI Work (or scripts/operator-stop)"
                )}
          </p>

          {!props.feedLive && (
            <div className="dh-banner is-reconnect" role="status" data-lf-home-reconnect="true">
              <strong>{tr("实时连接中断 · 正在重连", "Live connection lost · Reconnecting")}</strong>
              <span>
                {tr(
                  "以下保留最后一帧；恢复连接后自动继续更新。最后已知状态不代表正在运行。",
                  "The last frame is kept below; updates resume when the connection returns. The last known state does not mean it is still running."
                )}
              </span>
            </div>
          )}
          {disconnected && (
            <div className="dh-banner is-warn" role="status" data-lf-home-disconnected="true">
              <strong>{tr("AI 已断开", "AI disconnected")}</strong>
              <span>
                {tr(
                  "AI 客户端已断开连接；最后状态保留，不假装还在跑。重连后任务记录继续出现。",
                  "The AI client disconnected; the last state is kept and is not shown as still running. The record continues after it reconnects."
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
                {tr("恢复：桌面托盘 Resume AI Work", "Resume: desktop tray Resume AI Work")}
                <code>scripts/operator-stop resume</code>
              </span>
            </div>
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

          <div className="dh-activity-head">
            <span>{tr("活动", "Activity")}</span>
            {entries.length > 0 && <span className="n">{tr(`${entries.length} 条记录`, `${entries.length} entries`)}</span>}
          </div>
          {entries.length === 0 ? (
            <p className="dh-empty-activity" data-lf-thread-quiet="true">
              {tr("还没有活动记录。", "No activity recorded yet.")}
            </p>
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
                            "此版本没有逐次审批入口；需要确认的调用会立即失败（approval_unavailable）。",
                            "This build has no approval card; a call that needs confirmation fails immediately (approval_unavailable)."
                          )}
                        </p>
                      )}
                      {entry.image !== null && (
                        <div className="dh-shot" data-lf-thread-shot={entry.trace ?? entry.key}>
                          <ThreadImageButton
                            entry={entry}
                            alt={tr("截图", "Screenshot")}
                            onOpen={(src, alt) => setImageOpen({ src, alt })}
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
            <button type="button" className="dh-btn" data-lf-home-live="true" onClick={props.onOpenLive}>
              <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
                <path d="M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
              {tr("展开实时画面", "Open live view")}
            </button>
            <button type="button" className="dh-btn" data-lf-home-copy-id="true" onClick={() => void copyTaskId()}>
              <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
                <rect x="9" y="9" width="11" height="11" rx="2" />
                <path d="M5 15V6a2 2 0 0 1 2-2h9" strokeLinecap="round" />
              </svg>
              {copyState === "copied" ? tr("已复制任务 ID", "Task ID copied") : tr("复制任务 ID", "Copy task ID")}
            </button>
            <span className="dh-foot-note" data-lf-home-copy-state={copyState}>
              {copyState === "failed" ? tr("复制失败，请手动选择任务 ID", "Copy failed — select the task ID manually") : tr("只读工作台", "Read-only workbench")}
            </span>
          </footer>
        </section>
      </div>
      {imageOpen !== null && (
        <div className="dh-img-backdrop" onClick={() => setImageOpen(null)}>
          <div
            className="dh-img-modal"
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
