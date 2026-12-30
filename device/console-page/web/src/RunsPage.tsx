import { useCallback, useEffect, useRef, useState } from "react";
import { PageHeading } from "./PageHeading";
import { copyText } from "./copy";
import { Moment } from "./Clock";
import { clockTime, exactMoment, isoDate, message } from "./format";
import { useRequestGate } from "./requests";
import { age } from "./age";
import { callTool, ToolError, type Grant } from "./terminal";
import { jsonRpcFailureSentence } from "./jsonRpcFailure";
import { Skeleton } from "./ui/Skeleton";
import "./styles/records.css";
import {
  HISTORY_LIMIT,
  bytes,
  commandLine,
  exitChip,
  exitSentence,
  isTerminalRunState,
  runStateChip,
  runStateSentence,
  shortCommand,
  spellDuration,
  type RunRecord
} from "./runFormat";
import { runLimitDetail, runLimitation } from "./runHonesty";
import { readRunStatus, type StatusRead } from "./runStatus";
import { ErrorLine } from "./ui/ErrorLine";
import { tr, useTr } from "./local/locale";

/**
 * One failure line: the page's sentence, with the route's own answer kept as the line's title.
 */
type Failure = { text: string; detail: string };

/** The history read's own words, kept in one place: the skeleton stands while they are the note. */
const HISTORY_READING = "Reading the machine's run history…";

function readingHistory(tr: (zh: string, en: string) => string): string {
  return tr("正在读取这台电脑的运行历史…", HISTORY_READING);
}

/**
 * Runs, as a page: the history of the last runs and the record one kept.
 *
 * THERE IS NO RUN COMPOSER ON THE LOCAL PAGE. This page is the history (`runs.list`), the record a
 * row opens (`runs.get`), and the sentences that say what the history does and does not keep. The
 * old `#device/tools` CTA pointed at a retired page and changed the route behind the open drawer;
 * the action is now a Terminal handoff owned by the caller (or no button when the caller has no
 * terminal), and the copy says plainly that commands run in Terminal.
 *
 * A run is a device call like any other, so it goes through the same grant as the terminal, the
 * browser, memory and monitors. The history keeps no output bodies, so this page never grows an
 * output box for a run: it says why there is nothing to show instead. A task's observed output
 * tail belongs to that task's Run window while the task is live, not to this history.
 */

export function RunsPage({
  grant,
  focusRunId = null,
  onFocusConsumed,
  deviceOnline,
  onOpenTerminal,
  hidden = false,
  onCountChange
}: {
  grant: Grant;
  /** A run id carried from Activity; the page opens its record once, on arrival. */
  focusRunId?: string | null;
  onFocusConsumed?: () => void;
  /** The fleet's reachability, as the other device pages take it; `false` is the only fact. */
  deviceOnline?: boolean;
  /** Switch to the Terminal (the drawer's own tab); absent when no terminal is available. */
  onOpenTerminal?: () => void;
  /** Kept mounted while another local-tools tab is active; hidden pages keep their rows and record. */
  hidden?: boolean;
  /**
   * The count of loaded history rows, or null while unknown (not read yet, offline, or a failed
   * first read). A caller may show it as a badge without adding a second read or any polling.
   */
  onCountChange?: (count: number | null) => void;
}) {
  const t = useTr();
  const offline = deviceOnline === false;
  const [history, setHistory] = useState<RunRecord[]>([]);
  const [historyNote, setHistoryNote] = useState(HISTORY_READING);
  const [historyError, setHistoryError] = useState<Failure | null>(null);
  const [loadingHistory, setLoadingHistory] = useState(false);

  const [detail, setDetail] = useState<RunRecord | null>(null);
  const [detailId, setDetailId] = useState<string | null>(null);
  const [detailError, setDetailError] = useState<Failure | null>(null);
  // A status check is one separate, bounded question about the open run. Its answer is a
  // `StatusRead`, not a `RunRecord`, so it is never merged into the record above.
  const [status, setStatus] = useState<StatusRead | null>(null);
  const [statusBusy, setStatusBusy] = useState(false);
  const [copied, setCopied] = useState<"command" | null>(null);
  // The record opens on its short command. A 4,590-character `-EncodedCommand` used to be painted
  // whole and push Exit/Duration/Started more than a screen below the card; the full line is one
  // press away, and a different record always starts short again.
  const [fullCommand, setFullCommand] = useState(false);
  const detailRef = useRef<HTMLElement | null>(null);
  const rowButtons = useRef(new Map<string, HTMLButtonElement>());
  const refreshRef = useRef<HTMLButtonElement | null>(null);
  const detailPending = useRef<string | null>(null);

  // A failed first read has nothing to keep showing; a failed refresh must leave the previous rows
  // where they are, so the two cases are told apart by whether a list ever arrived.
  const listed = useRef(false);
  // Answer ordering belongs to a ticket: the history and one row's record each get their own, because
  // a refresh of the list must not discard a record that is still waiting.
  const historyGate = useRequestGate();
  const detailGate = useRequestGate();
  // The status answer has its own ticket: a refresh of the list or a new record must not make a
  // status read look current, and a status read must not hold up either of those requests.
  const statusGate = useRequestGate();
  const statusPending = useRef<string | null>(null);
  // The Activity → Runs handoff is consumed once. `show` is re-created every render, so the effect
  // reads the latest one through a ref instead of taking it as a dependency.
  const showRef = useRef<(row: RunRecord, supersede?: boolean) => boolean>(() => false);
  const focused = useRef<string | null>(null);
  const focusRef = useRef<string | null>(focusRunId);
  const onFocusConsumedRef = useRef(onFocusConsumed);
  const onCountChangeRef = useRef(onCountChange);
  focusRef.current = focusRunId;
  onFocusConsumedRef.current = onFocusConsumed;
  onCountChangeRef.current = onCountChange;

  // Leaving an open record — for another run, a different machine or Close — retires its status.
  // `begin()` invalidates a read still in flight, so a late answer cannot describe the new row.
  const clearStatus = useCallback(() => {
    statusGate.begin();
    statusPending.current = null;
    setStatus(null);
    setStatusBusy(false);
  }, [statusGate]);

  const read = useCallback(async () => {
    const ticket = historyGate.begin();
    setLoadingHistory(true);
    setHistoryError(null);
    try {
      const rows = JSON.parse(
        await callTool(grant, "runs.list", { limit: HISTORY_LIMIT })
      ) as RunRecord[];
      if (historyGate.stale(ticket)) return;
      listed.current = true;
      setHistory(rows);
      onCountChangeRef.current?.(rows.length);
      setHistoryNote(historyNoteFor(rows, tr));
      const target = focusRef.current;
      if (target && focused.current !== target && showRef.current({ id: target } as RunRecord, true)) {
        focused.current = target;
        onFocusConsumedRef.current?.();
      }
    } catch (cause) {
      if (historyGate.stale(ticket)) return;
      if (!listed.current) {
        setHistoryNote(
          tr("无法读取这台电脑的运行历史。", "The machine's run history could not be read.")
        );
      }
      // A device refusal (or a valid JSON-RPC error from the machine) is the machine answering, not
      // a transport outage: show its sentence and a next step instead of blaming the connection.
      const refused = cause instanceof ToolError && (cause.fromDevice || cause.status === 200);
      const sentence = message(cause);
      const rpc = jsonRpcFailureSentence(cause, tr);
      setHistoryError({
        text: refused
          ? rpc ??
            tr(
              `机器无法读取运行历史：${sentence}。请检查这台电脑的数据目录是否可读，然后重试。`,
              `The machine could not read the run history: ${sentence}. Check that this computer's data folder is readable, then try again.`
            )
          : tr(
              "无法读取运行历史。请刷新历史，或检查机器是否在线。",
              "The run history could not be read. Refresh the history, or check that the machine is online."
            ),
        detail: sentence
      });
    } finally {
      if (!historyGate.stale(ticket)) setLoadingHistory(false);
    }
  }, [grant, historyGate]);

  // A different grant is a different device's history. It also invalidates a row read that is still
  // waiting: its answer belongs to the device this page has left.
  useEffect(() => {
    historyGate.begin();
    detailGate.begin();
    clearStatus();
    detailPending.current = null;
    setLoadingHistory(false);
    listed.current = false;
    focused.current = null;
    setHistory([]);
    setHistoryNote(HISTORY_READING);
    setHistoryError(null);
    setDetail(null);
    setDetailId(null);
    setDetailError(null);
    setFullCommand(false);
    // A reset, a device switch or an offline machine leaves the count unknown until a read lands.
    onCountChangeRef.current?.(null);
    // A MACHINE THE FLEET SAYS IS DOWN IS NOT ASKED — the read cannot reach it, and the page would
    // sit on "Reading the device's run history…" until the console's dial timed out.
    if (offline) {
      // The shell notice already states the machine, its last-seen and that nothing on the page
      // can reach it (audit-44 F5); this line names only what is missing.
      setHistoryNote(tr("无法读取它的运行历史。", "Its run history cannot be read."));
      return;
    }
    void read();
  }, [read, historyGate, detailGate, clearStatus, offline]);

  // **A RUN LINK CAN ARRIVE AT A PAGE THAT IS ALREADY OPEN.** The focus used to be consumed only
  // inside a history read, so a hash change to #run/… while Runs was mounted loaded nothing and left
  // the previous sentence on screen. A new id now loads its record directly; the read path keeps its
  // own consumption for the first mount, and `focused` stops the two from loading the same run twice.
  //
  // **IT IS DECLARED AFTER THE DEVICE RESET ON PURPOSE.** That effect begins the gate, which
  // invalidates any read already in flight — correct for a device switch and fatal for this one on a
  // first mount, where the focus effect used to run first and have its answer discarded as stale:
  // an Activity → Runs link opened the history and never the run. Effects run in declaration order,
  // so the reset settles before the link asks for its record.
  useEffect(() => {
    if (offline || !focusRunId || focused.current === focusRunId) return;
    if (!showRef.current({ id: focusRunId } as RunRecord, true)) return;
    focused.current = focusRunId;
    onFocusConsumedRef.current?.();
  }, [focusRunId, offline]);

  // A route link supersedes the pending record; row presses remain single-flight. Return admission
  // synchronously so the route is consumed only after its request has started (or is already pending).
  const show = (row: RunRecord, supersede = false): boolean => {
    if (offline) return false;
    if (detailPending.current === row.id) return supersede;
    if (detailPending.current !== null && !supersede) return false;
    const ticket = detailGate.begin();
    detailPending.current = row.id;
    clearStatus();
    setDetailId(row.id);
    setDetailError(null);
    void (async () => {
      try {
        const record = JSON.parse(
          await callTool(grant, "runs.get", { id: row.id })
        ) as RunRecord;
        if (detailGate.stale(ticket)) return;
        // The status of the record being replaced is never the new record's status. Clear it here
        // as well as at admission: nothing from the outgoing card can survive the replacement.
        clearStatus();
        setDetail(record);
        setFullCommand(false);
      } catch (cause) {
        if (detailGate.stale(ticket)) return;
        setDetail(null);
        const refused = cause instanceof ToolError && (cause.fromDevice || cause.status === 200);
        const sentence = message(cause);
        const rpc = jsonRpcFailureSentence(cause, tr);
        setDetailError({
          text: refused
            ? rpc ??
              tr(
                `机器无法读取运行 ${row.id}：${sentence}。请重新选择它，或刷新历史。`,
                `The machine could not read run ${row.id}: ${sentence}. Choose it again, or refresh the history.`
              )
            : tr(
                `无法读取运行 ${row.id}。请重新选择它，或刷新历史。`,
                `Run ${row.id} could not be read. Choose it again, or refresh the history.`
              ),
          detail: sentence
        });
      } finally {
        // A superseded answer cannot release the request that replaced it.
        if (!detailGate.stale(ticket)) {
          detailPending.current = null;
          setDetailId(null);
        }
      }
    })();
    return true;
  };

  showRef.current = show;

  // The record has a separate reading pane. Bring a newly loaded record into view on a phone,
  // where the panes stack, and focus it so the next keyboard action belongs to the result.
  useEffect(() => {
    if (!detail) return;
    const reduceMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    detailRef.current?.scrollIntoView?.({ block: "nearest", behavior: reduceMotion ? "auto" : "smooth" });
    // **THE RECORD TAKES FOCUS WHEN IT ARRIVES.** The reading line told a screen reader that a read
    // was in flight and the record then appeared silently below it; the row's own button kept focus
    // only because the row now stays focusable (`aria-disabled`, not `disabled`), so the operator's
    // next Tab has somewhere to land. The card is the thing that changed, so it is the thing focused.
    detailRef.current?.focus?.();
  }, [detail]);

  const copyCommand = async (text: string) => {
    if (await copyText(text)) setCopied("command");
  };

  const closeDetail = () => {
    const selectedId = detailId ?? detail?.id;
    // Closing the inspector also owns any replacement read still in flight. Its late answer
    // cannot reopen the pane or release the busy state of a newer selection.
    detailGate.begin();
    detailPending.current = null;
    clearStatus();
    setDetailId(null);
    setDetail(null);
    setDetailError(null);
    setFullCommand(false);
    const opener = selectedId ? rowButtons.current.get(selectedId) : null;
    (opener ?? refreshRef.current)?.focus();
  };

  // **ONE PRESS, ONE BOUNDED READ.** There is no interval and no retry: the device's answer can be
  // `unknown`, and asking again automatically would turn an unconfirmed result into a guess. The
  // operator can press again when they choose; each press asks `readRunStatus` exactly once.
  const checkStatus = () => {
    if (!detail || offline || statusPending.current === detail.id) return;
    const id = detail.id;
    const ticket = statusGate.begin();
    statusPending.current = id;
    setStatus(null);
    setStatusBusy(true);
    void (async () => {
      try {
        const answer = await readRunStatus(grant, id);
        if (statusGate.stale(ticket)) return;
        setStatus(answer);
      } finally {
        // An answer that was superseded cannot release the gate of the check that replaced it.
        if (!statusGate.stale(ticket)) {
          statusPending.current = null;
          setStatusBusy(false);
        }
      }
    })();
  };

  // **THE RECORD SHOWS THE COMMAND'S START, NOT ALL OF IT.** The history row has always done this;
  // the record painted the full line, and a 4,590-character encoded command made the command block
  // 1,190 px of a 1,551 px card at 1440 (1,866 px of 2,299 px at 390) and pushed the facts off the
  // screen. The short form states exactly how much is hidden, the full line stays in `Copy command`,
  // and `Show full command` draws it again. The facts are above the command, so exit/duration/
  // started are readable without scrolling past any command at either width.
  const detailLine = detail ? commandLine(detail) : "";
  const detailShort = shortCommand(detailLine);
  const oneLine = detailLine.replace(/\s+/g, " ").trim();
  const commandShortened = detail !== null && oneLine.length > detailShort.length;
  const shownCommand = commandShortened ? detailShort : detailLine;
  const hiddenCharacters = commandShortened ? detailLine.length - (detailShort.length - 1) : 0;
  const noteText = historyNote === HISTORY_READING ? readingHistory(t) : historyNote;

  return (
    <div
      className="runs-page records-workspace"
      hidden={hidden || undefined}
      data-lf-runs-hidden={hidden ? "true" : undefined}
    >
      <PageHeading
        level={2}
        title={t("运行历史", "Run history")}
        // An empty history states its case in the history pane itself, so it stays on screen when
        // the page header is reduced to a compact toolbar in an embedded window or tools sheet.
        description={
          history.length === 0 && historyNote !== HISTORY_READING ? undefined : noteText
        }
        actions={
          <>
            <button
              type="button"
              ref={refreshRef}
              disabled={loadingHistory || offline}
              title={
                offline
                  ? t(
                      "机器离线；重新连接后会刷新历史",
                      "The machine is offline; the history refreshes when it reconnects"
                    )
                  : undefined
              }
              onClick={() => void read()}
            >
              {loadingHistory ? t("正在刷新…", "Refreshing…") : t("刷新历史", "Refresh history")}
            </button>
            {onOpenTerminal !== undefined && (
              <button
                type="button"
                className="btn primary runs-execution-entry"
                data-lf-runs-open-terminal="true"
                onClick={onOpenTerminal}
              >
                {t("打开终端", "Open Terminal")}
              </button>
            )}
          </>
        }
      />
      {historyError && <ErrorLine title={historyError.detail}>{historyError.text}</ErrorLine>}
      {historyError && listed.current && (
        <p className="hint">
          {t(
            "正在显示上次成功读取的历史；这些记录尚未刷新。",
            "Showing the last successful history read; these records have not been refreshed."
          )}
        </p>
      )}
      {detailId && (
        <p className="hint" role="status">
          {t(`正在读取运行 ${detailId}…`, `Reading run ${detailId}…`)}
        </p>
      )}
      {detailError && <ErrorLine title={detailError.detail}>{detailError.text}</ErrorLine>}

      <div className="runs-workarea">
        <section className="runs-history-pane" aria-label={t("最近的运行", "Recent runs")}>
          <h3>{t("最近的运行", "Recent runs")}</h3>
          {history.length === 0 && (loadingHistory || historyNote === HISTORY_READING) && (
            <Skeleton label={t("正在读取这台电脑的运行历史", "Reading the machine's run history")}>
              {[0, 1, 2].map((row) => (
                <Skeleton.Row key={row} />
              ))}
            </Skeleton>
          )}
          {history.length === 0 && !loadingHistory && historyNote !== HISTORY_READING && (
            <div className="runs-history-empty">
              <span className="records-empty-mark" aria-hidden="true">▤</span>
              <p className="hint">{noteText}</p>
            </div>
          )}
          {history.length > 0 && (
            <div
              className="scroll runs-history"
              role="region"
              aria-label={t("运行历史表格", "Run history table")}
              tabIndex={0}
              aria-busy={loadingHistory}
            >
              <table>
                <caption className="sr-only">
                  {t(
                    "最近的运行，最新的在前。选择一条命令以打开其记录。",
                    "Recent runs, newest first. Choose a command to open its record."
                  )}
                </caption>
                <thead>
                  <tr>
                    <th scope="col">{t("命令", "Command")}</th>
                    <th scope="col">{t("退出", "Exit")}</th>
                    <th scope="col">{t("耗时", "Duration")}</th>
                    <th scope="col">{t("开始时间", "Started")}</th>
                    <th scope="col">stdout / stderr</th>
                  </tr>
                </thead>
                <tbody>
                  {history.map((row) => (
                    <tr
                      key={row.id}
                      className={"runs-row" + (detail?.id === row.id ? " runs-row-active" : "")}
                    >
                      <td className="runs-command-cell">
                        <button
                          type="button"
                          className="runs-open"
                          ref={(button) => {
                            if (button) rowButtons.current.set(row.id, button);
                            else rowButtons.current.delete(row.id);
                          }}
                          aria-expanded={detail?.id === row.id}
                          aria-disabled={detailId !== null}
                          title={commandLine(row)}
                          onClick={() => void show(row)}
                        >
                          {shortCommand(commandLine(row))}
                        </button>
                      </td>
                      {/* THE PHONE CARD'S LABELS. The table head is hidden at <=639 px, so every fact
                          states what it is beside it; on the desktop these spans are `display: none`
                          and the header above is the only label, exactly as before. */}
                      <td className="runs-fact">
                        <span className="runs-fact-label">{t("退出", "Exit")}</span>
                        <span className={exitChip(row)}>{exitSentence(row, t)}</span>
                      </td>
                      <td className="runs-fact">
                        <span className="runs-fact-label">{t("耗时", "Duration")}</span>
                        <span className="runs-duration">{spellDuration(row.duration_ms)}</span>
                      </td>
                      <td className="runs-fact">
                        <span className="runs-fact-label">{t("开始时间", "Started")}</span>
                        {/* **THE START IS ONE CLOCK, AND ONE GRID CELL ON A PHONE (audit-43 F8).** The
                            row used to show only `31m 11s ago`, then the twenty-second list gave it the
                            Table's clock and age — but as three children of the phone's two-column
                            cell grid, so the age wrapped into the label's column under a dangling `·`
                            and, at 1440, stranded `ago` on its own line. `Moment` keeps the clock and
                            the age in one nowrap wrapper: the grid sees a label and one value, exactly
                            like every other fact, and the exact instant is the `<time>`'s title. */}
                        <Moment
                          ts={row.started_at_ms}
                          age={t(
                            `${age(Date.now() - row.started_at_ms)} 前`,
                            `${age(Date.now() - row.started_at_ms)} ago`
                          )}
                          className="runs-started"
                          ageClassName="hint"
                        />
                      </td>
                      <td className="runs-fact">
                        <span className="runs-fact-label">stdout / stderr</span>
                        <span className="mono">
                          {bytes(row.stdout_bytes)} / {bytes(row.stderr_bytes)}
                        </span>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>
        {detail && (
          <section
            className="runs-detail"
            aria-label={t("运行记录", "Run record")}
            aria-busy={detailId !== null}
            ref={detailRef}
            tabIndex={-1}
            onKeyDown={(event) => {
              if (event.key !== "Escape") return;
              event.preventDefault();
              event.stopPropagation();
              closeDetail();
            }}
          >
            <header>
              <div className="runs-record-heading">
                <h3>{t("运行记录", "Run record")}</h3>
                <strong className="mono">{detail.id}</strong>
              </div>
              <div className="actions">
                {/* The outgoing card stays visible while a replacement runs.get is pending;
                    a status press there would ask about a record about to be discarded. */}
                <button
                  type="button"
                  className="mini"
                  disabled={offline || statusBusy || detailId !== null}
                  title={
                    detailId !== null
                      ? t("下一条记录仍在加载", "The next record is still loading")
                      : offline
                        ? t(
                            "机器离线；无法读取其状态",
                            "The machine is offline; its status cannot be read"
                          )
                        : undefined
                  }
                  onClick={checkStatus}
                >
                  {statusBusy ? t("正在检查状态…", "Checking status…") : t("检查状态", "Check status")}
                </button>
                <button
                  type="button"
                  className="mini"
                  onClick={() => void copyCommand(commandLine(detail))}
                >
                  {copied === "command" ? t("已复制", "Copied") : t("复制命令", "Copy command")}
                </button>
                <button
                  type="button"
                  className="mini"
                  onClick={closeDetail}
                >
                  {t("关闭", "Close")}
                </button>
              </div>
            </header>
            {/* THE FACTS COME FIRST. The record exists to answer exit/duration/started, and the
                command can be arbitrarily long; the facts must not sit below it. */}
            <dl className="facts">
              <div>
                <dt>{t("退出", "Exit")}</dt>
                <dd className={exitChip(detail)}>{exitSentence(detail, t)}</dd>
              </div>
              <div>
                <dt>{t("耗时", "Duration")}</dt>
                <dd>{spellDuration(detail.duration_ms)}</dd>
              </div>
              <div>
                <dt>{t("开始时间", "Started")}</dt>
                {/* THE START IS AN INSTANT, NOT AN AGE. The record's own `started_at_ms` is painted
                    in the console's local clock (the day `isoDate` writes, the clock `clockTime`
                    writes), the exact moment — local to the second and the UTC instant — is the
                    `title`, and `dateTime` carries the UTC for anything that reads the record instead
                    of looking at it. The age stays beside it as the glance; it may move, the instant
                    may not. */}
                <dd>
                  <time
                    dateTime={new Date(detail.started_at_ms).toISOString()}
                    title={exactMoment(detail.started_at_ms)}
                  >
                    {isoDate(detail.started_at_ms)} {clockTime(detail.started_at_ms)}
                  </time>{" "}
                  <span className="hint">
                    · {t(`${age(Date.now() - detail.started_at_ms)} 前`, `${age(Date.now() - detail.started_at_ms)} ago`)}
                  </span>
                </dd>
              </div>
              <div>
                <dt>{t("工作目录", "Working directory")}</dt>
                <dd className="mono">{detail.cwd || t("未报告", "Not reported")}</dd>
              </div>
              <div>
                <dt>stdout</dt>
                <dd>{bytes(detail.stdout_bytes)}</dd>
              </div>
              <div>
                <dt>stderr</dt>
                <dd>{bytes(detail.stderr_bytes)}</dd>
              </div>
            </dl>
            {status && (
              <section className="runs-status" aria-label={t("运行状态", "Run status")}>
                <h3>{t("运行状态", "Run status")}</h3>
                <p className={runStateChip(status.state)}>{runStateSentence(status.state, t)}</p>
                {/* Only an observed result carries an exit, and only then when the bounded read
                    actually confirmed one. A non-terminal state never borrows the record's exit. */}
                {isTerminalRunState(status.state) && status.exit_code !== null && (
                  <p className="runs-status-exit">
                    {t(`观测到的退出码 ${status.exit_code}`, `Observed exit ${status.exit_code}`)}
                  </p>
                )}
                {status.next_action && (
                  <p className="hint">{nextActionText(status.next_action, t)}</p>
                )}
                {runLimitation(status.state) !== "" && (
                  <p className="hint">{runLimitation(status.state, t)}</p>
                )}
                {/* The short state sentence stays; this is the whole fixed caveat for a state that
                    still carries one. An observed terminal result closes it. */}
                {!isTerminalRunState(status.state) && (
                  <p className="hint" data-run-limit="history">
                    {runLimitDetail(status.state, t)}
                  </p>
                )}
              </section>
            )}
            <div className="runs-detail-command">
              <h3>{t("命令", "Command")}</h3>
              <p className="mono" id="runs-detail-command-text">
                {commandShortened && fullCommand ? detailLine : shownCommand}
              </p>
              {commandShortened && (
                <div className="runs-detail-command-more">
                  <button
                    type="button"
                    className="mini"
                    aria-expanded={fullCommand}
                    aria-controls="runs-detail-command-text"
                    onClick={() => setFullCommand((shown) => !shown)}
                  >
                    {fullCommand
                      ? t("隐藏完整命令", "Hide full command")
                      : t("显示完整命令", "Show full command")}
                  </button>
                  <span className="hint">
                    {fullCommand
                      ? t(
                          `完整命令共 ${grouped(detailLine.length)} 个字符。`,
                          `The full command is ${grouped(detailLine.length)} characters.`
                        )
                      : t(
                          `已隐藏 ${grouped(hiddenCharacters)} 个字符，共 ${grouped(detailLine.length)} 个。`,
                          `${grouped(hiddenCharacters)} of ${grouped(detailLine.length)} characters hidden.`
                        )}
                  </span>
                </div>
              )}
            </div>
            <div className="runs-retention">
              <h3>{t("没有保留的输出", "No retained output")}</h3>
              <p className="hint">
                {t(
                  "这是历史保留的记录。Runs 只保留元数据——每个流的大小，而不是字节内容——所以这里无法提供任何运行的输出正文，无论过去还是最近。任务的“运行”窗口会在任务进行时显示该任务观测到的输出尾部；那份观测属于该任务，不属于此历史。要运行命令并查看完成后的结果，请使用终端。",
                  "This is the record the history kept. Runs keeps metadata only — each stream's size, not its bytes — so output bodies are unavailable here for any run, past or recent. A task's Run window shows that task's observed output tail while the task is live; that observation belongs to the task, not to this history. To run a command and see its result when it finishes, use Terminal."
                )}
              </p>
              {onOpenTerminal !== undefined && (
                <button type="button" className="btn" data-lf-runs-open-terminal="true" onClick={onOpenTerminal}>
                  {t("打开终端", "Open Terminal")}
                </button>
              )}
            </div>
          </section>
        )}

        {!detail && (
          <aside className="runs-unselected">
            <span className="records-empty-mark" aria-hidden="true">▤</span>
            <h3>{t("运行记录", "Run record")}</h3>
            {/* THE RUN LIST BESIDE THIS PANE IS THE ACTION: every row opens this record. A
                Choose a run button here would be a second copy of that list, so the sentence
                names the choice instead (copy-audit #22 kept as PARTIAL). */}
            <p className="hint">
              {t(
                "选择一条命令以查看其退出码、耗时和流大小。Runs 只保留元数据，所以这里无法提供输出正文。",
                "Choose a command to inspect its exit, timing and stream sizes. Runs keeps metadata only, so output bodies are unavailable here."
              )}
            </p>
          </aside>
        )}

      </div>
    </div>
  );
}

function grouped(count: number): string {
  return String(count).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

/** The three fixed status next actions, localized at the point of display. */
function nextActionText(action: string, t: (zh: string, en: string) => string): string {
  switch (action) {
    case "Check the run history for another id":
      return t("请检查运行历史中的其他 ID", action);
    case "Check again; do not start a new run":
      return t("请再检查一次；不要启动新的运行", action);
    case "Check the connection and retry the status read":
      return t("请检查连接并重试状态读取", action);
    default:
      return action;
  }
}

function historyNoteFor(rows: RunRecord[], tr: (zh: string, en: string) => string = (_zh, en) => en): string {
  if (rows.length === 0) {
    // `HISTORY_LIMIT` is this page's request, not the device's retention: the device keeps
    // `HISTORY_LINES` (10_000, device/device/src/capabilities/runs.rs) and can answer up to 100
    // rows per read. Saying it keeps "the last 20" was false; the empty state names the request and
    // the page that now makes a run.
    return tr(
      `这台电脑上还没有运行记录。Runs 只读显示运行历史；要运行命令，请使用终端。本页请求最新的 ${HISTORY_LIMIT} 条运行，而机器保留的历史比这更多。`,
      "No runs yet on this machine. Runs shows run history only; to run a command, use Terminal. This page asks for the " +
        `newest ${HISTORY_LIMIT} runs, and the machine keeps more history than that.`
    );
  }
  const noun = rows.length === 1 ? tr("次运行", "run") : tr("次运行", "runs");
  // The device answers the newest rows up to the limit; only a full answer is worth calling the
  // newest N, because a shorter one is the whole history it had.
  const count =
    rows.length >= HISTORY_LIMIT
      ? `The newest ${HISTORY_LIMIT} ${noun}`
      : `${rows.length} recent ${noun}`;
  return tr(
    rows.length >= HISTORY_LIMIT
      ? `最新的 ${HISTORY_LIMIT} 次运行，最新的在前。选择一条命令以读取其记录。`
      : `最近的 ${rows.length} 次运行，最新的在前。选择一条命令以读取其记录。`,
    `${count}, newest first. Choose a command to read its record.`
  );
}
