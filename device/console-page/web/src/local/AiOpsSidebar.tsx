/**
 * The AI-operations sidebar (design/page.md §1.3, §3.1): the 320px column beside the stage.
 *
 * It is not a destination: selecting a task is page state (`summrise.local.task`), never an
 * address. The sidebar draws recent tasks on the empty state, and for the selected task its
 * header (`任务 / …` + summary), plan steps with action cards (or a flat card list for a no-plan
 * auto task — never a `3 / 5` fraction), approval cards bound in call position, the `AI 计划`
 * bar, and — only when the caller supplies their handlers — pause/takeover/end controls. The
 * P1 shell passes no operator handlers, so no half-wired control is drawn; P2–P4 wire them.
 *
 * States: the empty state `当前没有 AI 任务` is shown only after the first successful task read;
 * a failed read says so with Retry; a remote machine never claims an empty task list.
 */
import { AI_COPY } from "./localAiCopy";
import {
  aiPendingApprovals,
  aiRecentTasks,
  aiTasksNewestFirst,
  type AiApproval,
  type AiCallView,
  type AiInflightCall,
  type AiLiveStatus,
  type AiState,
  type AiTask,
  type AiTaskView,
  type AiWindowKind
} from "./localAiModel";
import { ActionCard } from "./ActionCard";
import { ApprovalCard } from "./ApprovalCard";
import {
  CheckIcon,
  ChevronIcon,
  EyeIcon,
  HandIcon,
  PauseIcon,
  PlayIcon,
  XIcon
} from "./aiIcons";

export type AiOpsSidebarProps = {
  ai: AiState;
  selectedTaskId: string | null;
  task: AiTask | null;
  view: AiTaskView | null;
  /** First successful `GET /api/local/tasks` has not answered yet / failed / answered. */
  readState: "connecting" | "ok" | "failed";
  remote: boolean;
  remoteListPending?: boolean;
  liveStatus: AiLiveStatus;
  feedState: "connecting" | "live" | "offline";
  operatorPaused: boolean;
  nowMs: number;
  opsOpen: boolean;
  onToggleOps: () => void;
  onSelectTask: (taskId: string | null) => void;
  onFocusWindow?: (window: AiWindowKind) => void;
  onOpenAccess: () => void;
  onRetry: () => void;
  /** P2+: pending approvals supplied by the page (events or a bounded read). */
  approvals?: readonly AiApproval[];
  onDecide?: (approvalId: string, decision: "allow_once" | "deny") => void;
  decidingApprovalId?: string | null;
  decisionError?: string | null;
  /** P2+: pause/resume the selected task. */
  onPauseTask?: () => void;
  onResumeTask?: () => void;
  pauseBusy?: boolean;
  pauseError?: string | null;
  /** P4: takeover/handback/end (only rendered when supplied). */
  onTakeover?: () => void;
  onHandback?: () => void;
  onEndTask?: () => void;
  takeoverBusy?: boolean;
  takeoverError?: string | null;
  inflightCalls?: readonly AiInflightCall[];
  onCancelCall?: (trace: string) => void;
  onRetryTakeover?: () => void;
};

function stepIcon(state: "pending" | "active" | "done" | "failed" | "waiting") {
  if (state === "done") return <CheckIcon size={11} />;
  if (state === "failed") return <XIcon size={9} />;
  if (state === "waiting") return <EyeIcon size={11} />;
  if (state === "active") return <span className="lf-spin" aria-hidden="true" />;
  return <span aria-hidden="true">·</span>;
}

export function AiOpsSidebar(props: AiOpsSidebarProps) {
  const {
    ai,
    selectedTaskId,
    task,
    view,
    readState,
    remote,
    remoteListPending = false,
    feedState,
    operatorPaused,
    nowMs,
    opsOpen,
    onToggleOps,
    onSelectTask,
    onFocusWindow,
    onOpenAccess,
    onRetry,
    approvals,
    onDecide,
    decidingApprovalId = null,
    decisionError = null,
    onPauseTask,
    onResumeTask,
    pauseBusy = false,
    pauseError = null,
    onTakeover,
    onHandback,
    onEndTask,
    takeoverBusy = false,
    takeoverError = null,
    inflightCalls = [],
    onCancelCall,
    onRetryTakeover
  } = props;
  const tasks = aiTasksNewestFirst(ai);
  const recent = aiRecentTasks(ai, 5);
  const pendingApprovals = approvals ?? aiPendingApprovals(ai, selectedTaskId ?? null);
  const feedLabel = feedState === "live" ? AI_COPY.live : feedState === "connecting" ? AI_COPY.connecting : AI_COPY.offline;
  const paused = task !== null && (task.paused || operatorPaused);
  const handed = task !== null && task.state === "handed_over";
  const ended = task !== null && (task.state === "completed" || task.state === "aborted" || task.state === "expired");

  const approvalByCall = new Map<string, AiApproval>();
  for (const approval of pendingApprovals) {
    if (approval.state === "pending" && approval.call !== null && !approvalByCall.has(approval.call)) approvalByCall.set(approval.call, approval);
  }
  const usedApprovals = new Set<string>();
  const renderApproval = (approval: AiApproval, call: AiCallView | null) => {
    usedApprovals.add(approval.approvalId);
    return (
      <ApprovalCard
        key={`approval:${approval.approvalId}`}
        approval={approval}
        call={call}
        targetLocal={!remote}
        feedLive={feedState === "live"}
        taskState={task?.state ?? null}
        nowMs={nowMs}
        busy={decidingApprovalId === approval.approvalId}
        error={decidingApprovalId === approval.approvalId || decisionError === null ? null : decisionError}
        onDecide={remote ? undefined : onDecide}
      />
    );
  };
  const renderCall = (call: AiCallView) => {
    const approval = approvalByCall.get(call.trace);
    if (approval !== undefined) return renderApproval(approval, call);
    return <ActionCard key={call.trace} call={call} onFocusWindow={onFocusWindow} />;
  };
  const loneApprovals = pendingApprovals.filter((approval) => approval.state === "pending" && !usedApprovals.has(approval.approvalId) && (approval.call === null || !view?.cards.some((call) => call.trace === approval.call)));

  let body: React.ReactNode;
  if (task === null || selectedTaskId === null) {
    if (readState === "connecting") {
      body = (
        <div className="lf-ops-loading" data-lf-ai-loading="true" role="status">
          <span className="lf-spin" aria-hidden="true" />
          {AI_COPY.loading}
        </div>
      );
    } else if (readState === "failed") {
      body = (
        <div className="lf-ops-error" data-lf-ai-error="true" role="alert">
          <span>{AI_COPY.feedFailed}</span>
          <button type="button" className="lf-btn lf-btn-small" data-lf-ai-retry="true" onClick={onRetry}>
            {AI_COPY.retry}
          </button>
        </div>
      );
    } else if (remote && remoteListPending) {
      body = (
        <div className="lf-ops-empty" data-lf-ai-remote-pending="true">
          <p className="lf-ops-empty-title">{AI_COPY.remoteListPending}</p>
          <p>{AI_COPY.remoteReadOnly}</p>
          <button type="button" className="lf-btn lf-btn-small" data-lf-ai-retry="true" onClick={onRetry}>
            {AI_COPY.retry}
          </button>
        </div>
      );
    } else if (recent.length === 0) {
      body = (
        <div className="lf-ops-empty" data-lf-ai-empty="true">
          <p className="lf-ops-empty-title">{AI_COPY.empty}</p>
          <p>{remote ? AI_COPY.remoteReadOnly : AI_COPY.emptyHint}</p>
          {!remote ? (
            <button type="button" className="lf-btn lf-btn-small" data-lf-ai-open-access="true" onClick={onOpenAccess}>
              {AI_COPY.viewAccess}
            </button>
          ) : null}
        </div>
      );
    } else {
      body = (
        <>
          <p className="lf-ops-section-title">{AI_COPY.recent}</p>
          <ul className="lf-recent-list" data-lf-recent-list="true">
            {recent.map((entry) => (
              <li key={entry.id}>
                <button type="button" className="lf-recent-task" data-lf-recent-task={entry.id} onClick={() => onSelectTask(entry.id)}>
                  {entry.origin === "auto" ? <span className="lf-auto-tag">{AI_COPY.originLabel.auto}</span> : null}
                  <span className="lf-recent-task-title">{entry.title || AI_COPY.untitledTask}</span>
                  <span className="lf-recent-task-state">{AI_COPY.taskState[entry.state]}</span>
                </button>
              </li>
            ))}
          </ul>
          <p className="lf-ops-sub">{AI_COPY.pickTaskHint}</p>
          {!remote ? (
            <div className="lf-ops-clients">
              <span className="lf-ops-clients-label">{AI_COPY.clients}</span>
              <button type="button" className="lf-btn lf-btn-small" data-lf-ai-open-access="true" onClick={onOpenAccess}>
                {AI_COPY.viewAccess}
              </button>
            </div>
          ) : null}
        </>
      );
    }
  } else {
    const title = task.title || AI_COPY.untitledTask;
    body = (
      <>
        <div className="lf-ops-task" data-lf-ops-task={task.id}>
          {tasks.length > 1 ? (
            <div className="lf-ops-task-row">
              <select
                className="lf-task-select"
                id="lf-ops-task-select"
                data-lf-ops-task-select="true"
                aria-label={AI_COPY.taskPickerLabel}
                value={selectedTaskId}
                onChange={(event) => onSelectTask(event.currentTarget.value)}
              >
                {tasks.map((entry) => (
                  <option key={entry.id} value={entry.id}>
                    {entry.title || AI_COPY.untitledTask} · {AI_COPY.taskState[entry.state]}
                  </option>
                ))}
              </select>
            </div>
          ) : null}
          <h2 className="lf-ops-task-title" data-lf-ops-task-title="true">
            <span className="lf-ops-task-prefix">{AI_COPY.task}：</span>{title}
          </h2>
          {view !== null ? (
            <p className="lf-ops-task-summary" data-lf-ops-summary="true">
              {view.summary}
            </p>
          ) : null}
          <div className="lf-ops-flags">
            {task.origin === "auto" ? (
              <span className="lf-auto-tag" data-lf-flag="auto">
                {AI_COPY.originLabel.auto}
              </span>
            ) : null}
            {task.state !== "running" ? (
              <span className="lf-flag" data-lf-flag={ended ? "ended" : "handed"}>
                {AI_COPY.taskState[task.state]}
              </span>
            ) : null}
            {task.aiDetached && task.state === "running" ? (
              <span className="lf-flag" data-lf-flag="detached">
                {AI_COPY.aiDetached}
              </span>
            ) : null}
            {paused && !handed ? (
              <span className="lf-flag" data-lf-flag="paused">
                {AI_COPY.aiPaused}
              </span>
            ) : null}
          </div>
          {paused && !handed && task.state === "running" ? (
            <div className="lf-pause-bar" data-lf-pause-bar="true" role="status">
              <span>{AI_COPY.aiPaused}</span>
              {onResumeTask !== undefined ? (
                <button type="button" className="lf-btn lf-btn-small" data-lf-task-resume="true" disabled={pauseBusy} onClick={onResumeTask}>
                  {pauseBusy ? AI_COPY.resumePending : AI_COPY.resumeTask}
                </button>
              ) : null}
            </div>
          ) : null}
          {handed ? (
            <div className="lf-banner-handover" data-lf-handover-banner="true" role="status">
              <span>{AI_COPY.handedOverPause}</span>
              {onHandback !== undefined ? (
                <button type="button" className="lf-btn lf-btn-small" data-lf-task-handback="true" disabled={takeoverBusy} onClick={onHandback}>
                  {takeoverBusy ? AI_COPY.handbackPending : AI_COPY.handback}
                </button>
              ) : null}
            </div>
          ) : null}
          {task.aiDetached && task.state === "running" && !paused ? (
            <p className="lf-ops-sub" data-lf-ops-detached="true">
              {AI_COPY.detachedNote}
            </p>
          ) : null}
          {ended ? (
            <p className="lf-ops-sub" data-lf-ops-ended="true">
              {AI_COPY.taskEndedNote}
            </p>
          ) : null}
          {task.state === "running" && view !== null && view.cards.length === 0 ? (
            <p className="lf-ops-sub" data-lf-ops-waiting="true">
              {AI_COPY.waitingFirstCall}
            </p>
          ) : null}
        </div>

        {view !== null && view.hasPlan ? (
          <div className="lf-steps" data-lf-steps="true" data-lf-steps-kind="plan" role="list" aria-label={AI_COPY.plan}>
            {view.steps.map((step) => (
              <div className="lf-step" key={step.index} role="listitem" data-lf-step={step.index} data-lf-step-state={step.state}>
                <span className="lf-step-ico" aria-hidden="true">
                  {stepIcon(step.state)}
                </span>
                <div className="lf-step-main">
                  <div className="lf-step-row">
                    <span className="lf-step-title">{step.title}</span>
                    <span className="lf-step-state">{AI_COPY.stepState[step.state]}</span>
                  </div>
                  {step.calls.length > 0 ? <div className="lf-step-calls">{step.calls.map(renderCall)}</div> : null}
                </div>
              </div>
            ))}
          </div>
        ) : null}

        {view !== null && view.cards.length > 0 && !view.hasPlan ? (
          <div className="lf-steps" data-lf-steps="true" data-lf-steps-kind="flat" aria-label={AI_COPY.task}>
            {(view.hasPlan ? view.unplanned : view.cards).map(renderCall)}
          </div>
        ) : null}
        {view !== null && view.hasPlan && view.unplanned.length > 0 ? (
          <div className="lf-steps" data-lf-steps="true" data-lf-steps-kind="unplanned" aria-label={AI_COPY.plan}>
            {view.unplanned.map(renderCall)}
          </div>
        ) : null}

        {loneApprovals.map((approval) => renderApproval(approval, null))}

        {view !== null && view.hasPlan && view.progress !== null ? (
          <div className="lf-plan" data-lf-plan="true">
            <div className="lf-plan-head">
              <span>{AI_COPY.planTitle}</span>
              <span className="lf-plan-count" data-lf-plan-count="true">
                {AI_COPY.progress(view.progress.done, view.progress.total)}
              </span>
            </div>
            <div
              className="lf-plan-bar"
              role="progressbar"
              aria-label={AI_COPY.planTitle}
              aria-valuemin={0}
              aria-valuemax={view.progress.total}
              aria-valuenow={view.progress.done}
            >
              <i style={{ width: `${view.progress.total === 0 ? 0 : Math.round((view.progress.done / view.progress.total) * 100)}%` }} />
            </div>
            {view.nextStep !== null ? (
              <p className="lf-plan-note">
                {AI_COPY.nextStep("")}
                <b>{view.nextStep}</b>
              </p>
            ) : null}
          </div>
        ) : null}

        {pauseError !== null || decisionError !== null || takeoverError !== null ? (
          <p className="lf-approval-error" role="alert" data-lf-ops-error="true">
            {pauseError ?? decisionError ?? takeoverError}
          </p>
        ) : null}
        {inflightCalls.length > 0 ? (
          <div className="lf-takeover-prompt" data-lf-takeover-prompt="true">
            <p>{AI_COPY.waitInflight}</p>
            <ul>
              {inflightCalls.map((call) => (
                <li key={call.trace}>
                  <code>{call.tool || call.trace}</code>
                  <span>{aiElapsedMsLabel(call.elapsedMs)}</span>
                </li>
              ))}
            </ul>
            <div className="lf-ops-actions">
              {onCancelCall !== undefined ? (
                <button
                  type="button"
                  className="lf-btn lf-btn-small"
                  data-lf-cancel-inflight="true"
                  onClick={() => inflightCalls.forEach((call) => onCancelCall(call.trace))}
                >
                  {AI_COPY.cancelAndTakeover}
                </button>
              ) : null}
              {onRetryTakeover !== undefined ? (
                <button type="button" className="lf-btn lf-btn-small" data-lf-retry-takeover="true" onClick={onRetryTakeover}>
                  {AI_COPY.retryWait}
                </button>
              ) : null}
            </div>
          </div>
        ) : null}
      </>
    );
  }

  const showFoot = task !== null && selectedTaskId !== null && (!remote || onTakeover === undefined) && (onPauseTask !== undefined || onResumeTask !== undefined || onTakeover !== undefined || onEndTask !== undefined || (handed && onHandback !== undefined));
  const canPause = task !== null && task.state === "running" && !handed && (paused ? onResumeTask !== undefined : onPauseTask !== undefined);

  return (
    <aside
      className={`lf-ops${opsOpen ? " is-open" : ""}`}
      data-lf-ops="true"
      data-lf-ops-open={opsOpen ? "true" : "false"}
      data-lf-ops-state={ended ? "ended" : handed ? "handed_over" : paused ? "paused" : task !== null ? "running" : "empty"}
      aria-label={AI_COPY.ops}
    >
      <div className="lf-ops-head">
        <h2 className="lf-ops-title">
          {AI_COPY.ops}
          <span className="lf-ops-live" data-lf-ai-feed={feedState}>
            {feedState === "live" ? <i aria-hidden="true" /> : null}
            {feedLabel}
          </span>
        </h2>
        <button
          type="button"
          className="lf-ops-toggle"
          data-lf-ops-toggle="true"
          aria-expanded={opsOpen}
          aria-controls="lf-ops-body"
          onClick={onToggleOps}
        >
          {opsOpen ? AI_COPY.collapse : AI_COPY.expand}
          <ChevronIcon size={12} />
        </button>
      </div>
      <div className="lf-ops-body" id="lf-ops-body" data-lf-ops-body="true">
        <div className="lf-ops-scroll">{body}</div>
        {showFoot ? (
          <div className="lf-ops-foot" data-lf-ops-foot="true">
            {handed ? (
              <div className="lf-ops-actions">
                {onHandback !== undefined ? (
                  <button type="button" className="lf-btn" data-lf-task-handback="true" disabled={takeoverBusy} onClick={onHandback}>
                    {takeoverBusy ? AI_COPY.handbackPending : AI_COPY.handback}
                  </button>
                ) : null}
                {onEndTask !== undefined ? (
                  <button type="button" className="lf-btn" data-lf-task-end="true" onClick={onEndTask}>
                    {AI_COPY.endTask}
                  </button>
                ) : null}
              </div>
            ) : (
              <div className="lf-ops-actions">
                {canPause ? (
                  <button
                    type="button"
                    className="lf-btn"
                    data-lf-task-pause={paused ? "resume" : "pause"}
                    disabled={pauseBusy}
                    onClick={paused ? onResumeTask : onPauseTask}
                  >
                    {paused ? <PlayIcon size={11} /> : <PauseIcon size={11} />}
                    {pauseBusy ? (paused ? AI_COPY.resumePending : AI_COPY.pausePending) : paused ? AI_COPY.resumeTask : AI_COPY.pauseTask}
                  </button>
                ) : null}
                {onTakeover !== undefined && task?.state === "running" && !handed ? (
                  <button type="button" className="lf-btn lf-btn-primary" data-lf-task-takeover="true" disabled={takeoverBusy} onClick={onTakeover}>
                    <HandIcon size={12} />
                    {takeoverBusy ? AI_COPY.takingOver : AI_COPY.takeover}
                  </button>
                ) : null}
                {onEndTask !== undefined && task !== null && !ended && task.state !== "handed_over" && onTakeover === undefined ? (
                  <button type="button" className="lf-btn" data-lf-task-end="true" onClick={onEndTask}>
                    {AI_COPY.endTask}
                  </button>
                ) : null}
              </div>
            )}
            {onTakeover !== undefined && task?.state === "running" && !handed ? <p className="lf-ops-hint">{AI_COPY.takeoverHint}</p> : null}
          </div>
        ) : null}
      </div>
    </aside>
  );
}

function aiElapsedMsLabel(ms: number): string {
  const seconds = Math.max(0, Math.round(ms / 1000));
  return `${seconds}s`;
}
