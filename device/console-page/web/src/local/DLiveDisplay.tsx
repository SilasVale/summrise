/**
 * 操作显示: the live, read-only view of what the AI is doing right now, attached to the task.
 *
 * While a local task is running the thread shows one small card: a plain-language action line,
 * the plan step, and the latest real live signal (browser picture, terminal text or command
 * output from the existing observe stream). `放大` opens the same view full-window with tabs for
 * the kinds that have a frame. There is no pause/approval/takeover/end control here; stopping
 * the AI is the desktop tray's job. No frame is invented: with no signal the card says what it
 * is waiting for and keeps the last real frame through pause/disconnect.
 */
import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { useTr } from "./locale";
import type { AiTask, AiTaskView } from "./localAiModel";
import type { ObserveState } from "./observeState";
import { liveFacts, liveKindOfCall, liveSignalBelongsToCall, tailLines, type LiveKind, type LiveSignal } from "./dLiveModel";
import { trapTabKey } from "./focusTrap";
import { trayStop } from "./trayCopy";
import "./dLiveDisplay.css";

export type DLiveDisplayProps = {
  task: AiTask;
  view: AiTaskView;
  observation: ObserveState;
  paused: boolean;
  disconnected: boolean;
  feedLive: boolean;
  /** A group machine's Task: read-only here, and stopping it happens on that computer. */
  remote?: boolean;
};

const CARD_TAIL_LINES = 10;

function kindLabel(kind: LiveKind, tr: (zh: string, en: string) => string): string {
  switch (kind) {
    case "browser":
      return tr("画面", "Screen");
    case "terminal":
      return tr("终端", "Terminal");
    case "run":
      return tr("命令", "Command");
  }
}

/** A tail that stays pinned to the newest line while the operator is at the bottom. */
function LiveText(props: {
  text: string;
  kind: LiveKind;
  mode: "card" | "panel";
  truncated: boolean;
  stale?: boolean;
  tr: (zh: string, en: string) => string;
}) {
  const ref = useRef<HTMLPreElement | null>(null);
  const stick = useRef(true);
  const tail = props.mode === "card" ? tailLines(props.text, CARD_TAIL_LINES) : { shown: props.text, clipped: false };
  useEffect(() => {
    const el = ref.current;
    if (el === null) return;
    if (props.mode === "card" || stick.current) el.scrollTop = el.scrollHeight;
  }, [props.text, props.mode]);
  const lines = tail.shown === "" ? 0 : tail.shown.split("\n").length;
  return (
    <pre
      ref={ref}
      className="dh-live-text"
      data-lf-live-output={props.kind}
      data-lf-live-mode={props.mode}
      aria-label={
        props.stale
          ? props.kind === "run"
            ? props.tr("上一步的命令输出", "Previous command output")
            : props.tr("上一步的终端输出", "Previous terminal output")
          : props.kind === "run"
            ? props.tr("命令实时输出", "Live command output")
            : props.tr("终端实时输出", "Live terminal output")
      }
      onScroll={(event) => {
        const el = event.currentTarget;
        stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
      }}
    >
      {tail.shown}
      {props.mode === "panel" && props.truncated && (
        <span className="dh-live-truncated" data-lf-live-truncated="true">
          {"\n"}
          {props.tr("输出超过上限，只保留最后一段。", "The output exceeded the limit; only the latest part is kept.")}
        </span>
      )}
      {lines === 0 && props.mode === "panel" && (
        <span className="dh-live-awaiting">{props.tr("等待输出…", "Waiting for output…")}</span>
      )}
    </pre>
  );
}

function LiveStage(props: {
  kind: LiveKind | null;
  signal: LiveSignal | undefined;
  mode: "card" | "panel";
  placeholder: string;
  pulse?: boolean;
  stale?: boolean;
  tr: (zh: string, en: string) => string;
}): ReactNode {
  const { kind, signal, mode, placeholder, pulse = true, stale = false, tr } = props;
  if (kind === null || signal === undefined) {
    return (
      <div className="dh-live-placeholder" data-lf-live-placeholder="true">
        {pulse && <span className="dh-live-pulse" aria-hidden="true" />}
        <p>{placeholder}</p>
      </div>
    );
  }
  if (kind === "browser" && signal.image !== null) {
    return (
      <img
        className="dh-live-image"
        data-lf-live-image="true"
        data-lf-live-mode={mode}
        src={`data:${signal.image.mime};base64,${signal.image.data}`}
        alt={stale ? tr("上一步的画面", "The previous step's view") : tr("AI 正在操作的画面", "What the AI is doing")}
      />
    );
  }
  return <LiveText text={signal.text ?? ""} kind={kind} mode={mode} truncated={signal.truncated} stale={stale} tr={tr} />;
}

export function DLiveDisplay(props: DLiveDisplayProps): ReactNode {
  const { task, view, observation, paused, disconnected, feedLive, remote = false } = props;
  const tr = useTr();
  const [expanded, setExpanded] = useState(false);
  const [pinnedKind, setPinnedKind] = useState<LiveKind | null>(null);
  const expandRef = useRef<HTMLButtonElement | null>(null);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const wasOpen = useRef(false);
  const id = useId();
  const titleId = id + "-live-title";
  const eyebrowId = id + "-live-eyebrow";
  const panelId = id + "-live-panel";
  const tabId = (kind: LiveKind) => id + "-live-tab-" + kind;
  const ended = task.state !== "running" && task.state !== "handed_over";

  useEffect(() => {
    setExpanded(false);
    setPinnedKind(null);
  }, [task.id]);

  useEffect(() => {
    if (!expanded) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        setExpanded(false);
        return;
      }
      if (event.key === "Tab") trapTabKey(event, panelRef.current);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [expanded]);

  useEffect(() => {
    if (expanded) {
      wasOpen.current = true;
      return;
    }
    if (wasOpen.current) {
      wasOpen.current = false;
      expandRef.current?.focus();
    }
  }, [expanded]);

  const facts = liveFacts(task, view, observation);
  const shownKind = facts.primary;
  const shownSignal = shownKind !== null ? facts.signals[shownKind] : undefined;
  const panelKind = pinnedKind !== null && facts.signals[pinnedKind] !== undefined ? pinnedKind : facts.primary;
  const expandedSignal = panelKind !== null ? facts.signals[panelKind] : undefined;
  const shownStale =
    !ended &&
    facts.runningCall !== null &&
    shownSignal !== undefined &&
    !liveSignalBelongsToCall(shownSignal, facts.runningCall);
  const panelStale =
    !ended &&
    facts.runningCall !== null &&
    expandedSignal !== undefined &&
    !liveSignalBelongsToCall(expandedSignal, facts.runningCall);

  type Badge = { key: string; text: string; tone: "live" | "warn" | "muted" };
  const badgeFor = (stale: boolean): Badge => {
    if (ended) return { key: "ended", text: tr("已结束", "Ended"), tone: "muted" };
    if (disconnected) return { key: "disconnected", text: tr("AI 已断开", "AI disconnected"), tone: "warn" };
    if (paused) return { key: "paused", text: tr("已暂停", "Paused"), tone: "warn" };
    if (!feedLive || observation.phase === "reconnecting") {
      return { key: "reconnecting", text: tr("正在重连", "Reconnecting"), tone: "warn" };
    }
    switch (observation.phase) {
      case "live":
        return stale
          ? { key: "stale", text: tr("上一步", "Previous step"), tone: "muted" }
          : { key: "live", text: tr("实时", "Live"), tone: "live" };
      case "connecting":
        return { key: "connecting", text: tr("连接中", "Connecting"), tone: "muted" };
      case "unavailable":
        return { key: "unavailable", text: tr("画面不可用", "View unavailable"), tone: "muted" };
      case "ended":
        return { key: "ended", text: tr("已停止更新", "Stopped updating"), tone: "muted" };
      default:
        return { key: "waiting", text: tr("等待画面", "Waiting for the view"), tone: "muted" };
    }
  };
  const cardBadge = badgeFor(shownStale);
  const panelBadge = badgeFor(panelStale);

  const lastCall = view.cards.length > 0 ? view.cards[view.cards.length - 1]! : null;
  const lastFailed =
    facts.runningCall === null &&
    lastCall !== null &&
    (lastCall.state === "failed" || lastCall.state === "denied" || lastCall.state === "refused" || lastCall.state === "expired");

  const action = ((): string => {
    if (ended) return tr("任务已结束", "Task ended");
    if (disconnected) return tr("AI 已断开", "The AI disconnected");
    if (paused) return tr("AI 已暂停", "AI is paused");
    if (!feedLive || observation.phase === "reconnecting") return tr("连接中断，正在重连", "Connection lost; reconnecting");
    if (facts.runningCall !== null) {
      return tr(`AI 正在：${facts.runningCall.title}`, `AI is doing: ${facts.runningCall.title}`);
    }
    if (lastFailed) return tr("最近一步失败，AI 正在继续处理", "The last step failed; the AI is continuing");
    if (facts.step !== null) return tr(`正在做：${facts.step.title}`, `Now: ${facts.step.title}`);
    return tr("AI 正在继续任务", "The AI is continuing");
  })();

  const stepText =
    !ended && facts.step !== null
      ? tr(`第 ${facts.step.n} 步 / 共 ${facts.step.total} 步 · ${facts.step.title}`, `Step ${facts.step.n} of ${facts.step.total} · ${facts.step.title}`)
      : null;

  const placeholder = ((): string => {
    if (ended) return tr("任务已结束，没有可显示的末帧。", "The task ended; no final frame is available.");
    if (disconnected) return tr("AI 已断开；重连后这里会自动继续。", "The AI disconnected; the view continues after it reconnects.");
    if (paused) return tr("AI 已暂停；恢复后这里会继续显示画面。", "The AI is paused; the view resumes after you resume it.");
    if (!feedLive || observation.phase === "reconnecting") return tr("正在重连实时画面…", "Reconnecting to the live view…");
    if (observation.phase === "unavailable") {
      return tr("实时画面暂不可用；下面的任务记录仍会更新。", "The live view is unavailable; the task record below still updates.");
    }
    if (observation.phase === "ended") return tr("实时画面已停止更新。", "The live view stopped updating.");
    if (observation.phase === "connecting") return tr("正在打开实时画面…", "Opening the live view…");
    if (facts.runningCall !== null) {
      const title = facts.runningCall.title || facts.runningCall.tool;
      if (liveKindOfCall(facts.runningCall) !== null) {
        return tr(
          `正在等待这一步（${title}）的实时画面…`,
          `Waiting for this step's live view (${title})…`
        );
      }
      return tr(
        `这一步（${title}）没有实时画面；结果会出现在下面的活动记录里。`,
        `This step (${title}) has no live view; its result will appear in the activity below.`
      );
    }
    return tr("AI 正在准备下一步；开始操作后画面会显示在这里。", "The AI is preparing its next step; the view appears here when it starts.");
  })();

  const staleNoteFor = (stale: boolean, kind: LiveKind | null): string | null => {
    if (!stale || facts.runningCall === null) return null;
    const title = facts.runningCall.title || facts.runningCall.tool;
    if (liveKindOfCall(facts.runningCall) === kind) {
      return tr(
        `正在等待这一步（${title}）的画面；当前显示的是上一步的画面。`,
        `Waiting for this step's view (${title}); the frame shown is from the previous step.`
      );
    }
    return tr(
      `这一步（${title}）没有实时画面；当前显示的是上一步的画面，结果会出现在下面的活动记录里。`,
      `This step (${title}) has no live view; the frame shown is from the previous step and the result will appear in the activity below.`
    );
  };
  const cardStaleNote = staleNoteFor(shownStale, shownKind);
  const panelStaleNote = staleNoteFor(panelStale, panelKind);

  const showTabs = facts.tabs.length > 1;
  const cardTail = shownKind !== null && shownKind !== "browser" && shownSignal !== undefined ? tailLines(shownSignal.text ?? "", CARD_TAIL_LINES) : null;
  const cardClipped = cardTail !== null && (cardTail.clipped || shownSignal?.truncated === true);

  return (
    <>
      <section
        className={"dh-live is-" + cardBadge.tone + (ended ? " is-ended" : "")}
        data-lf-live-display="true"
        data-lf-live-kind={shownKind ?? "none"}
        data-lf-live-badge={cardBadge.key}
        data-lf-live-ended={ended ? "true" : undefined}
        aria-label={tr("操作显示", "Live view")}
      >
        <div className="dh-live-head">
          <div className="dh-live-heading">
            <p className="dh-live-eyebrow">{tr("操作显示", "Live view")}</p>
            <p className="dh-live-action" data-lf-live-action="true">
              {action}
            </p>
            {stepText !== null && (
              <p className="dh-live-step" data-lf-live-step="true">
                {stepText}
              </p>
            )}
          </div>
          <div className="dh-live-controls">
            <span className={"dh-live-badge is-" + cardBadge.tone} data-lf-live-badge-label="true">
              <i aria-hidden="true" />
              {cardBadge.text}
            </span>
            <button type="button" className="dh-btn" data-lf-live-expand="true" ref={expandRef} onClick={() => setExpanded(true)}>
              <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
                <path d="M9 4H4v5M15 4h5v5M9 20H4v-5M15 20h5v-5" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
              {tr("放大", "Expand")}
            </button>
          </div>
        </div>
        <div
          className={"dh-live-stage" + (shownKind === null ? " is-empty" : shownKind === "browser" ? " is-image" : " is-text")}
          data-lf-live-stage="true"
        >
          <LiveStage
            kind={shownKind}
            signal={shownSignal}
            mode="card"
            placeholder={placeholder}
            pulse={!ended}
            stale={shownStale}
            tr={tr}
          />
        </div>
        {cardStaleNote !== null && (
          <p className="dh-live-stale" role="status" data-lf-live-stale-note="true">
            {cardStaleNote}
          </p>
        )}
        {cardClipped && (
          <p className="dh-live-more" data-lf-live-more="true">
            {tr("只显示最后 10 行，点「放大」看全部。", "Showing the last 10 lines; Expand for the full output.")}
          </p>
        )}
        <div className="dh-live-foot">
          {ended ? (
            <span>{tr("只读记录；任务已结束。", "Read-only record; the task has ended.")}</span>
          ) : remote ? (
            <>
              <span>{tr("只读查看，不会打断 AI。", "Read-only; it never interrupts the AI.")}</span>
              <span>
                {tr(
                  `要停止 AI，请在任务所在电脑上${trayStop(tr)}。`,
                  `To stop the AI on that computer: ${trayStop(tr)}.`
                )}
              </span>
            </>
          ) : (
            <>
              <span>{tr("只读查看，不会打断 AI。", "Read-only; it never interrupts the AI.")}</span>
              <span>{tr(`停止 AI：${trayStop(tr)}`, `Stop AI: ${trayStop(tr)}`)}</span>
            </>
          )}
        </div>
      </section>

      {expanded && (
        <div
          className="dh-live-backdrop"
          data-lf-live-overlay="true"
          onClick={() => setExpanded(false)}
        >
          <div
            className="dh-live-panel"
            ref={panelRef}
            role="dialog"
            aria-modal="true"
            aria-labelledby={eyebrowId + " " + titleId}
            data-lf-live-panel="true"
            onClick={(event) => event.stopPropagation()}
          >
            <header className="dh-live-panel-head">
              <div className="dh-live-panel-heading">
                <p className="dh-live-eyebrow" id={eyebrowId}>
                  {tr("操作显示", "Live view")}
                </p>
                <h2 id={titleId} data-lf-live-panel-title="true">
                  {task.title || tr("未命名任务", "Untitled task")}
                </h2>
                <p className="dh-live-action" data-lf-live-panel-action="true">
                  {action}
                </p>
                {stepText !== null && <p className="dh-live-step">{stepText}</p>}
              </div>
              <div className="dh-live-controls">
                <span
                  className={"dh-live-badge is-" + panelBadge.tone}
                  data-lf-live-panel-badge={panelBadge.key}
                >
                  <i aria-hidden="true" />
                  {panelBadge.text}
                </span>
                <button type="button" className="dh-btn" data-lf-live-close="true" onClick={() => setExpanded(false)} autoFocus>
                  {tr("关闭", "Close")}
                </button>
              </div>
            </header>
            {showTabs && (
              <div className="dh-live-tabs" role="tablist" aria-label={tr("选择要看的实时内容", "Choose what to watch")}>
                {facts.tabs.map((kind, index) => (
                  <button
                    key={kind}
                    type="button"
                    role="tab"
                    id={tabId(kind)}
                    aria-controls={panelId}
                    aria-selected={panelKind === kind}
                    tabIndex={panelKind === kind ? 0 : -1}
                    className={"dh-live-tab" + (panelKind === kind ? " on" : "")}
                    data-lf-live-tab={kind}
                    onClick={() => setPinnedKind(kind)}
                    onKeyDown={(event) => {
                      const keys = ["ArrowLeft", "ArrowRight", "Home", "End"];
                      if (!keys.includes(event.key)) return;
                      event.preventDefault();
                      let next = index;
                      if (event.key === "ArrowLeft") next = (index - 1 + facts.tabs.length) % facts.tabs.length;
                      else if (event.key === "ArrowRight") next = (index + 1) % facts.tabs.length;
                      else if (event.key === "Home") next = 0;
                      else next = facts.tabs.length - 1;
                      const target = facts.tabs[next]!;
                      setPinnedKind(target);
                      document.getElementById(tabId(target))?.focus();
                    }}
                  >
                    {kindLabel(kind, tr)}
                  </button>
                ))}
              </div>
            )}
            <div
              id={panelId}
              className={
                "dh-live-panel-stage" + (panelKind === null ? " is-empty" : panelKind === "browser" ? " is-image" : " is-text")
              }
              data-lf-live-panel-stage="true"
              data-lf-live-panel-kind={panelKind ?? "none"}
              role="tabpanel"
              aria-labelledby={showTabs && panelKind !== null ? tabId(panelKind) : titleId}
            >
              <LiveStage
                kind={panelKind}
                signal={expandedSignal}
                mode="panel"
                placeholder={placeholder}
                pulse={!ended}
                stale={panelStale}
                tr={tr}
              />
            </div>
            {panelStaleNote !== null && (
              <p className="dh-live-stale" role="status" data-lf-live-panel-stale-note="true">
                {panelStaleNote}
              </p>
            )}
            <footer className="dh-live-panel-foot">
              {ended ? (
                <span>{tr("只读记录；任务已结束。", "Read-only record; the task has ended.")}</span>
              ) : remote ? (
                <span>
                  {tr(
                    `只读查看，不会打断 AI。本页不能暂停或结束远程任务；要停止 AI，请在任务所在电脑上${trayStop(tr)}。`,
                    `Read-only; it never interrupts the AI. This page cannot pause or end a remote task; to stop the AI on that computer: ${trayStop(tr)}.`
                  )}
                </span>
              ) : (
                <span>
                  {tr(
                    `只读查看，不会打断 AI。要停止 AI：${trayStop(tr)}。`,
                    `Read-only; it never interrupts the AI. To stop the AI: ${trayStop(tr)}.`
                  )}
                </span>
              )}
              <span>
                <kbd>Esc</kbd> {tr("关闭", "Close")}
              </span>
            </footer>
          </div>
        </div>
      )}
    </>
  );
}

export default DLiveDisplay;
