import { useEffect, useRef, useState } from "react";
import { Clock } from "./Clock";
import type { LiveLine, StartedCall } from "./liveActivity";
import { sessionActivity } from "./sessionActivity";
import {
  buildSessionSpine,
  drift,
  groupEnd,
  groupHeader,
  isUnknownRow,
  receiptParts,
  type SpineGroup,
  type SpineRow
} from "./sessionSpine";
import { LIVE_LIMIT } from "./useLiveActivity";
import { isDeviceLocalPath } from "./deviceLocal";
import { TxnAbort } from "./TxnAbort";
import { useTr } from "./local/locale";
import "./styles/activity.css";

/** How far the rows may scroll before the reader is treated as reading older activity. */
const SCROLL_AWAY_PX = 8;

/** The tone words a row badge prints, in both languages; `ok` renders no badge. */
const TONE_WORDS: Record<string, readonly [zh: string, en: string]> = {
  running: ["运行中", "running"],
  failed: ["失败", "failed"],
  unknown: ["未确认", "unknown"],
  committed: ["已提交", "committed"],
  aborted: ["已中止", "aborted"],
  refused: ["已拒绝", "refused"],
  session: ["终端", "terminal"]
};

function toneWord(tone: string, tr: (zh: string, en: string) => string): string {
  const pair = TONE_WORDS[tone];
  return pair ? tr(pair[0], pair[1]) : tone;
}

/** The actor chip in the page's language; token labels are device data and stay verbatim. */
function actorLabel(row: SpineRow, tr: (zh: string, en: string) => string): string {
  switch (row.actor.kind) {
    case "you":
      return tr("你", "You");
    case "session":
      return tr("终端", "Terminal");
    case "unknown":
      return tr("未记录", "Not recorded");
    case "client":
      return row.actor.label === "Client" ? tr("AI 客户端", "AI client") : row.actor.label;
  }
}

/** One call row: the console's own card, unchanged, plus the neutral shape an unknown row takes. */
function RowCard({
  row,
  neutral,
  onJump
}: {
  row: SpineRow;
  neutral: boolean;
  onJump?: (text: string) => void;
}) {
  const t = useTr();
  const tone = neutral ? "unknown" : (row.tone ?? (row.outcome === "failed" ? "failed" : "ok"));
  const title = row.title ?? t("未知事件", "Unknown event");
  return (
    <li className={"activity-card tone-" + tone}>
      <div className="activity-card-meta">
        <span className={"chip activity-actor actor-" + row.actor.kind} title={row.actor.title}>
          {actorLabel(row, t)}
        </span>
        <Clock ts={row.atMs} />
        {neutral ? (
          // Neutral on purpose: the page cannot say what this row means, only that it is there.
          <span className="activity-card-state state-unknown">
            {t("未知事件", "unknown event")}
          </span>
        ) : tone !== "ok" ? (
          <span className={"activity-card-state state-" + tone}>{toneWord(tone, t)}</span>
        ) : null}
      </div>
      {row.actor.kind === "session" ? (
        <p className="activity-card-title">{title}</p>
      ) : (
        <code className="activity-card-title">{title}</code>
      )}
      {row.facts !== undefined && row.facts.length > 0 && (
        <p className="activity-card-facts">{row.facts.join(" · ")}</p>
      )}
      {neutral && row.rowKind !== undefined && (
        <p className="activity-card-kind">{row.rowKind}</p>
      )}
      {!neutral && tone !== "running" && row.jump !== undefined && onJump !== undefined && (
        <button type="button" className="mini activity-card-jump" onClick={() => onJump(row.jump!)}>
          {t("在终端中显示", "Show in terminal")}
        </button>
      )}
    </li>
  );
}

/**
 * One transaction, as the record describes it.
 *
 * The header is the purpose and its author's claim badge; the receipt separates the declaration
 * from the device's observations before the calls retained in this window. An open group states
 * that no end was recorded. Only the transaction's author may end it.
 */
function GroupBlock({
  group,
  onJump,
  local = false
}: {
  group: SpineGroup;
  onJump?: (text: string) => void;
  /** Device-local context only: the abort endpoint is loopback + panel-token gated (TxnAbort). */
  local?: boolean;
}) {
  const t = useTr();
  const header = groupHeader(group);
  const end = groupEnd(group);
  const parts = receiptParts(group);
  // At most one hint per receipt, and none when the declaration and the observation agree.
  const hint = drift(group);
  return (
    <li className={"activity-group state-" + group.state}>
      <header className="activity-group-head">
        <div className="activity-group-heading">
          <h3 className="activity-group-purpose">{header.purpose}</h3>
          <span className={"activity-card-state state-" + header.state}>{header.state}</span>
        </div>
        <div className="activity-group-attribution">
          <span
            className={"chip activity-group-badge" + (header.badge === "unattributed" ? " is-unattributed" : "")}
            title={header.claim}
          >
            {header.badge === "claim" ? t("声明", "claim") : t("未记录作者", "Author not recorded")}
          </span>
          {header.author !== null && (
            <span className="activity-group-author">
              {t("由", "by")} <span className="activity-actor-name">{header.author}</span>
            </span>
          )}
        </div>
      </header>

      {parts !== null ? (
        // The receipt's two parts: what the transaction declared, and what the device observed.
        // The observation carries the receipt's own counts, never this window's count of the rows
        // below it. The hint under them says where the two disagree, from the receipt alone.
        <div className="activity-group-receipt">
          <p className="activity-group-declared">
            <span className="activity-group-receipt-label">
              {t("事务声明：", "Transaction said:")}
            </span>{" "}
            {parts.declared}
          </p>
          <p className="activity-group-observed">
            <span className="activity-group-receipt-label">
              {t("机器记录：", "Machine recorded:")}
            </span>{" "}
            <span className="mono">{parts.observed}</span>
          </p>
          {hint !== null && (
            <p className="activity-group-drift receipt-drift">
              <span className="activity-group-receipt-label">{t("差异", "Difference")}</span> {hint}
            </p>
          )}
        </div>
      ) : (
        <p className={"activity-group-foot" + (end.open ? " is-open" : "")}>{end.sentence}</p>
      )}
      {local && group.state === "working" && group.txn !== null && (
        <TxnAbort txnId={group.txn} enabled />
      )}
      <div className="activity-group-record">
        <p className="evidence-label">{t("此窗口中的调用", "Calls in this window")}</p>
        <ul className="activity-group-calls">
          {[...group.calls].reverse().map((row) => (
            <RowCard
              key={row.id}
              row={row}
              // The spine's own class, not a second reading of the outcome: an unplaceable row is
              // neutral wherever it is drawn, including inside a group.
              neutral={isUnknownRow(row)}
              onJump={onJump}
            />
          ))}
        </ul>
      </div>
    </li>
  );
}

export type ActivityRailProps = {
  /** The active tab's device session; only this session's rows are drawn. */
  session: string;
  /** The grant's machine; another machine's calls never enter the rail. */
  deviceId: string;
  /** The console's live lines, newest first, from the same window the terminal card reads. */
  lines: readonly LiveLine[];
  /** Calls the proxy has announced and not cleared. Optional for a test or a page without a feed. */
  running?: readonly StartedCall[];
  /** The feed's state. A page that renders the rail without a feed is still connecting. */
  state?: "connecting" | "live" | "offline";
  /** Lines the console's buffer dropped that no reread has covered yet. */
  lagged?: number;
  /** The operator's names for token ids, so a client is known by its token rather than a guess. */
  tokenNames: ReadonlyMap<string, string>;
  /** Search the active xterm's scrollback for the text a finished write carried. */
  onJump?: (text: string) => void;
  /**
   * Device-local context (the `/console-app` mount). Defaults to the path check; the abort
   * control renders only here, because its endpoint is loopback + panel-token gated.
   */
  deviceLocal?: boolean;
};

/**
 * The active session's activity, beside its terminal.
 *
 * This is not a second Activity page: it is the same live window, narrowed to the tab in front. A
 * row is drawn only when the record proves the active device and session (see `sessionActivity`).
 * Calls the record cannot place are counted under the list, never attributed to the tab; no label
 * claims a model or a person, because a token is a credential, not proof of either.
 *
 * The rail is deliberately poorer than a command history: the console streams a 200-line
 * machine-wide window and keeps no per-session record, so the footer states that a call older than
 * the window is absent. A running call has no output or percentage here, because the console has
 * neither; it says running and shows the bounded arguments that were published with it.
 *
 * A finished `terminal.write` with typed input is the one row with a jump: the xterm on this tab
 * already holds the text, and the search addon can show it. The jump is a native button, so Tab
 * reaches it; the list is a named scroll region, so a keyboard reader can scroll the rows too.
 */
export function ActivityRail({
  session,
  deviceId,
  lines,
  running = [],
  state = "live",
  lagged = 0,
  tokenNames,
  onJump,
  deviceLocal
}: ActivityRailProps) {
  const t = useTr();
  const local =
    deviceLocal ??
    (typeof window !== "undefined" && isDeviceLocalPath(window.location.pathname));
  const { rows, withheld } = sessionActivity(lines, running, deviceId, session, tokenNames);
  const listRef = useRef<HTMLDivElement | null>(null);
  const newestId = rows.length > 0 ? rows[0].id : null;
  const seenNewest = useRef<string | null>(null);
  const [scrolledAway, setScrolledAway] = useState(false);
  const [newRows, setNewRows] = useState(0);

  // A tab switch is a different session in the same rail: forget the old reading position without
  // remounting the rail (and never the xterms in the stage beside it).
  useEffect(() => {
    seenNewest.current = null;
    setScrolledAway(false);
    setNewRows(0);
    if (listRef.current) listRef.current.scrollTop = 0;
  }, [session, deviceId]);

  // The pill is only honest when the reader is away from the newest row: at the top, a new row is
  // already in front of them. The id is the row's, so a re-render that does not add anything raises
  // nothing.
  useEffect(() => {
    if (
      seenNewest.current !== null &&
      newestId !== null &&
      newestId !== seenNewest.current &&
      scrolledAway
    ) {
      setNewRows((count) => count + 1);
    }
    seenNewest.current = newestId;
  }, [newestId, scrolledAway]);

  const onScroll = () => {
    const element = listRef.current;
    if (!element) return;
    const away = element.scrollTop > SCROLL_AWAY_PX;
    setScrolledAway(away);
    if (!away) setNewRows(0);
  };

  const showNewest = () => {
    const element = listRef.current;
    if (element) element.scrollTop = 0;
    setScrolledAway(false);
    setNewRows(0);
  };

  const spine = buildSessionSpine(rows);
  // The document is oldest first (reading order); the rail draws the newest entry first, and each
  // group's newest call first, because the newest fact is what a person watching wants at the top.
  const entriesNewestFirst = [...spine.entries].reverse();

  const note =
    state === "connecting"
      ? t("正在连接控制台的实时活动…", "Connecting to the console's live activity…")
      : state === "offline"
        ? t(
            "实时活动连接已离线。下方是本页上次读取的记录；重新连接前不会收到新内容。",
            "The live activity connection is offline. The rows below are what this page last read; nothing new can arrive until it reconnects."
          )
        : null;

  return (
    <aside className="activity-rail" aria-label={t("终端活动", "Terminal activity")}>
      <header className="activity-rail-head">
        <h2>{t("活动", "Activity")}</h2>
        <span className={"activity-rail-state-badge is-" + state}>
          <span className="activity-rail-dot" aria-hidden="true" />
          {t(
            state === "live" ? "实时" : state === "connecting" ? "连接中" : "离线",
            state
          )}
        </span>
        <div className="activity-rail-totals">
          <span className="activity-rail-count">
            {t(
              `${rows.length} 条记录`,
              `${rows.length} ${rows.length === 1 ? "row" : "rows"}`
            )}
          </span>
          {spine.counts.unknown > 0 && (
            // An unplaceable row is never dropped: the count is how the page admits it cannot say
            // what those rows mean.
            <span className="activity-rail-unknown">
              {t(`${spine.counts.unknown} 条未知`, `${spine.counts.unknown} unknown`)}
            </span>
          )}
        </div>
      </header>

      {note !== null && (
        <p className="activity-rail-note" role="status">
          {note}
        </p>
      )}

      <div className="activity-rail-body">
        <div
          ref={listRef}
          className="activity-rail-list"
          role="region"
          aria-label={t("活动记录", "Activity rows")}
          tabIndex={0}
          onScroll={onScroll}
        >
          {rows.length > 0 ? (
            <ul className="activity-rail-cards">
              {entriesNewestFirst.map((entry) => {
                if (entry.kind === "goal") {
                  const { divider } = entry;
                  return (
                    <li
                      key={"goal:" + divider.id}
                      className="activity-divider"
                      role="separator"
                      aria-label={
                        divider.goal === null
                          ? t("目标已清除", "Goal cleared")
                          : t("已设置目标", "Goal set")
                      }
                    >
                      <span className="activity-divider-label">
                        {divider.goal === null
                          ? t("目标已清除", "goal cleared")
                          : t("已设置目标", "goal set")}
                      </span>
                      <span className="activity-divider-text">
                        {divider.goal?.text ?? t("此终端没有目标", "the terminal has no goal")}
                      </span>
                      <span className="activity-divider-by">
                        {t("由", "by")}{" "}
                        <span className="activity-actor-name">{divider.author.label}</span>
                      </span>
                    </li>
                  );
                }
                if (entry.kind === "txn") {
                  return (
                    <GroupBlock
                      key={"txn:" + (entry.group.txn ?? entry.group.startedAtMs)}
                      group={entry.group}
                      onJump={onJump}
                      local={local}
                    />
                  );
                }
                return (
                  <RowCard
                    key={entry.row.id}
                    row={entry.row}
                    neutral={entry.neutral}
                    onJump={onJump}
                  />
                );
              })}
            </ul>
          ) : state === "live" ? (
            <p className="hint activity-rail-empty">
              {t(
                "本页打开后，此终端尚未记录到活动。",
                "No activity recorded for this terminal since this page opened."
              )}
            </p>
          ) : null}
        </div>

        {scrolledAway && newRows > 0 && (
          <button type="button" className="activity-rail-new" onClick={showNewest}>
            {t("有新活动", "New activity")}
          </button>
        )}
      </div>

      <footer className="activity-rail-foot">
        {withheld > 0 && (
          <p className="hint">
            {t(
              `这台电脑上有 ${withheld} 个调用未显示，因为它们没有指明终端。正在运行但未指明终端的调用也会计入；从审计文件读回的快照行不带终端或证据。`,
              `${withheld} ${withheld === 1 ? "call" : "calls"} on this machine ${withheld === 1 ? "is" : "are"} withheld because ${withheld === 1 ? "it names" : "they name"} no terminal. Running calls that name no terminal are counted too; snapshot rows read back from the audit file carry no terminal or evidence.`
            )}
          </p>
        )}
        {lagged > 0 && (
          <p className="hint">
            {t(
              `控制台丢弃了 ${lagged} 条实时记录行，本页无法读取；窗口在该处有缺口。`,
              `The console dropped ${lagged} ${lagged === 1 ? "live line" : "live lines"} this page could not read; the window has a hole at that point.`
            )}
          </p>
        )}
        <details className="activity-rail-retention">
          <summary>
            {t(
              `实时 ${LIVE_LIMIT} 行窗口 · 记录限制`,
              `Live ${LIVE_LIMIT}-line window · record limits`
            )}
          </summary>
          <p className="hint">
            {t(
              `此栏读取控制台的实时 ${LIVE_LIMIT} 行全机窗口。它不保留单个终端的历史；早于窗口的调用就是缺失，不会被重建，丢弃的行也绝不会被编造。`,
              `This rail reads the console's live ${LIVE_LIMIT}-line machine-wide window. It keeps no per-terminal history; a call older than the window is absent, not reconstructed, and a dropped line is never invented.`
            )}
          </p>
          <p className="hint">
            {t(
              "每个分组只显示此窗口仍保留的调用；回执中的总数来自机器本身，本页不会在其上追加。",
              "A group shows the calls this window still holds; a receipt's totals are the machine's own, and this page never adds to them."
            )}
          </p>
        </details>
      </footer>
    </aside>
  );
}
