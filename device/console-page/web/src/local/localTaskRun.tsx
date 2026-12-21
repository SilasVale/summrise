/**
 * Task-scoped Run window content: one task's own `runs.exec` executions, read-only.
 *
 * The window is never a machine Runs history: its entries come from `taskRunEntries` (task
 * sessions, the task's own observation stream and its runs.exec calls). For a local task the
 * selected run's metadata is read with `runs.get`; output is only the observed tail, bounded by
 * the observation stream. Older runs keep metadata only in the Runs tool, so the footer says so
 * and links there instead of claiming a full output body exists.
 */
import { useEffect, useRef, useState } from "react";
import { clockTime, exactMoment } from "../format";
import {
  bytes,
  commandLine,
  exitSentence,
  spellDuration,
  type RunRecord
} from "../runFormat";
import { useAiCopy } from "./localAiCopy";
import type { TaskRunEntry } from "./taskRuns";

export type TaskRunWindowProps = {
  entries: readonly TaskRunEntry[];
  selected: TaskRunEntry | null;
  remote: boolean;
  loadRunRecord: ((runId: string) => Promise<RunRecord>) | null;
  onSelect: (key: string) => void;
  onOpenRuns: (runId: string | null) => void;
};

function stateWordOf(selected: TaskRunEntry, record: RunRecord | undefined): string {
  const fromFrame = selected.frame?.frame?.runState?.toLowerCase() ?? "";
  if (fromFrame !== "") return fromFrame;
  const fromCall = selected.callState;
  if (fromCall === "running" || fromCall === "waiting" || fromCall === "pending") return fromCall;
  if (record !== undefined) {
    if (record.timed_out) return "timed_out";
    if (record.exit_code === null) return "signalled";
    return record.exit_code === 0 ? "succeeded" : "failed";
  }
  if (selected.stateWord !== "") return selected.stateWord;
  if (fromCall === "done") return "succeeded";
  return "";
}

function stateTone(word: string): "ok" | "bad" | "run" | "wait" | "" {
  if (word === "succeeded") return "ok";
  if (word === "failed" || word === "timed_out" || word === "signalled" || word === "cancelled") return "bad";
  if (word === "running" || word === "open") return "run";
  if (word === "waiting" || word === "pending" || word === "accepted") return "wait";
  return "";
}

export function TaskRunWindow(props: TaskRunWindowProps) {
  const C = useAiCopy();
  const { entries, selected, remote, loadRunRecord, onSelect, onOpenRuns } = props;
  const [records, setRecords] = useState<Record<string, RunRecord>>({});
  const [loading, setLoading] = useState(false);
  const [failed, setFailed] = useState(false);
  const activeTabRef = useRef<HTMLButtonElement>(null);

  const selectedRunId = selected?.runId ?? null;
  const record = selectedRunId !== null ? records[selectedRunId] : undefined;

  useEffect(() => {
    let cancelled = false;
    if (
      selectedRunId === null ||
      remote ||
      loadRunRecord === null ||
      record !== undefined ||
      selected === null
    ) {
      setLoading(false);
      setFailed(false);
      return;
    }
    setLoading(true);
    setFailed(false);
    void loadRunRecord(selectedRunId)
      .then((result) => {
        if (cancelled) return;
        setRecords((previous) => ({ ...previous, [selectedRunId]: result }));
      })
      .catch(() => {
        if (!cancelled) setFailed(true);
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [selectedRunId, selected?.stateWord, loadRunRecord, remote, record]);

  // Run tabs wrap into rows; keep the selected run visible when the operator opens the window
  // or picks another run, without scrolling the rest of the stage.
  useEffect(() => {
    const tab = activeTabRef.current;
    if (tab !== null && typeof tab.scrollIntoView === "function") {
      tab.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  }, [selected?.key, entries.length]);

  if (selected === null) {
    return (
      <div className="task-run-pane task-run-empty" data-lf-task-run-pane="true" data-lf-task-run-empty="true">
        <span className="records-empty-mark" aria-hidden="true">▤</span>
        <b>{C.taskRunWindow}</b>
        <p className="hint">{C.taskRunEmpty}</p>
      </div>
    );
  }

  const word = stateWordOf(selected, record);
  const tone = stateTone(word);
  const stateLabel =
    (C.taskRunState[word] ?? (selected.callState !== null ? C.callState[selected.callState] : "")) || "—";
  const command = record !== undefined ? commandLine(record) : selected.commandHint;
  const tail = selected.frame?.frame?.tail ?? selected.frame?.frame?.text ?? "";
  const frameTruncated = selected.frame?.frame?.truncated === true;
  const callPending = selected.callState === "pending" || selected.callState === "waiting";
  const startedAtMs = record?.started_at_ms ?? selected.startedAtMs;
  const emptyTail = callPending
    ? selected.callState === "waiting"
      ? C.callState.waiting
      : C.taskRunPending
    : selected.callState === "running"
      ? C.taskRunRunningTail
      : C.taskRunNoTail;

  return (
    <div
      className="task-run-pane"
      data-lf-task-run-pane="true"
      data-lf-task-run-current={selected.runId ?? selected.key}
      data-lf-task-run-state={word || selected.callState || ""}
    >
      {entries.length > 1 && (
        <div className="task-run-tabs" role="tablist" aria-label={C.taskRunWindow} data-lf-task-run-tabs="true">
          {entries.map((entry) => (
            <button
              key={entry.key}
              ref={entry.key === selected.key ? activeTabRef : undefined}
              type="button"
              role="tab"
              aria-selected={entry.key === selected.key}
              aria-label={entry.runId !== null ? `${C.taskRunLabel(entry.ordinal)} · ${entry.runId}` : C.taskRunLabel(entry.ordinal)}
              title={entry.runId ?? undefined}
              className={"task-run-tab" + (entry.key === selected.key ? " on" : "")}
              data-lf-task-run-tab={entry.runId ?? entry.key}
              onClick={() => onSelect(entry.key)}
            >
              {C.taskRunLabel(entry.ordinal)}
            </button>
          ))}
        </div>
      )}

      <div className="task-run-summary">
        <div className="task-run-command-row">
          <span className="task-run-prompt" aria-hidden="true">$</span>
          <code className="task-run-command" title={command} data-lf-task-run-command="true">
            {command === "" ? "—" : command}
          </code>
          <span className={"task-run-state" + (tone === "" ? "" : ` ${tone}`)} data-lf-task-run-state-label="true">
            {stateLabel}
          </span>
        </div>
        <dl className="task-run-facts">
          <div>
            <dt>{C.taskRunExitLabel}</dt>
            <dd>{record !== undefined ? exitSentence(record) : "—"}</dd>
          </div>
          <div>
            <dt>{C.taskRunDurationLabel}</dt>
            <dd>{record !== undefined ? spellDuration(record.duration_ms) : "—"}</dd>
          </div>
          <div>
            <dt>{C.taskRunStartedLabel}</dt>
            <dd>
              {startedAtMs !== null ? (
                <time dateTime={new Date(startedAtMs).toISOString()} title={exactMoment(startedAtMs)}>
                  {clockTime(startedAtMs)}
                </time>
              ) : "—"}
            </dd>
          </div>
          <div className="task-run-fact-wide">
            <dt>{C.taskRunCwdLabel}</dt>
            <dd className="mono" title={record?.cwd !== undefined && record.cwd !== "" ? record.cwd : undefined}>
              {record !== undefined ? (record.cwd === "" ? "/" : record.cwd) : "—"}
            </dd>
          </div>
          <div className="task-run-fact-wide">
            <dt>{C.taskRunStreamsLabel}</dt>
            <dd>
              {record !== undefined
                ? `${bytes(record.stdout_bytes)} / ${bytes(record.stderr_bytes)}`
                : "—"}
            </dd>
          </div>
        </dl>
        {loading && <p className="task-run-note" data-lf-task-run-loading="true">{C.taskRunLoading}</p>}
        {failed && !loading && <p className="task-run-note warn" data-lf-task-run-load-error="true">{C.taskRunLoadFailed}</p>}
      </div>

      <section className="task-run-output" aria-label={C.taskRunOutputLabel}>
        <header>
          <b>{C.taskRunOutputLabel}</b>
          <span>{C.taskRunTailNote}</span>
        </header>
        {tail !== "" ? (
          <div className="task-run-tail-panel">
            <pre className="task-run-tail" data-lf-task-run-tail="true">{tail}</pre>
            <div className="task-run-tail-end">{C.taskRunTailEnd}</div>
          </div>
        ) : (
          <div className="task-run-tail-empty" data-lf-task-run-tail-empty="true">{emptyTail}</div>
        )}
        {frameTruncated && <p className="task-run-truncated" role="status">{C.taskRunTruncated}</p>}
      </section>

      <footer className="task-run-foot">
        <span className="hint">{remote ? C.taskRunRemoteNote : C.taskRunHistoryNote}</span>
        {!remote && (
          <button
            type="button"
            className="mini"
            data-lf-task-run-open-runs="true"
            onClick={() => onOpenRuns(selected.runId)}
          >
            {C.taskRunOpenRecord}
          </button>
        )}
      </footer>
    </div>
  );
}
