/**
 * 设置 → 更新: the launcher's current/previous version facts and the supported
 * "restore the previous version" handoff.
 *
 * `GET /api/local/update` is the only truth for the versions and rollback eligibility. The
 * rollback action calls `POST /api/local/update/rollback`; the service may exit while the
 * launcher switches, so a network failure is NOT shown as a failed rollback: the page says it
 * is switching and re-checks `/api/local/update` until the new version is readable. A structured
 * refusal (4xx/5xx with a code) is shown as an error and the current pointer stays untouched.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { useTr } from "./locale";
import { readLocalSnapshot, type FetchLike } from "../localApi";

export type UpdateVersion = { version: string; channel: string | null };

export type UpdateState = {
  current: UpdateVersion | null;
  previous: UpdateVersion | null;
  canRollback: boolean;
  rollbackVersion: string | null;
  reason: string | null;
  installRoot: string | null;
};

export type DUpdateRollbackProps = {
  fetchFn?: FetchLike;
  /** Restart the desktop app through the local tool door; when absent the restart card is hidden. */
  restartFn?: () => Promise<string>;
  /** Test seam: interval for the post-handoff re-check. */
  pollMs?: number;
  /** Test seam: number of post-handoff re-checks. */
  pollCount?: number;
};

type PanelUpdate = {
  phase: string | null;
  to: string | null;
  outcome: string | null;
  lastResultAtMs: number | null;
  lastCheckAtMs: number | null;
};

const REASON_TEXT: Record<string, { zh: string; en: string }> = {
  no_previous_version: { zh: "没有可恢复的上一版。更新后会自动保留上一版，出了问题可以一键恢复。", en: "No previous version to restore. After an update, the previous version is kept so you can restore it in one click." },
  previous_pointer_unusable: { zh: "上一版指针不可用，无法恢复。", en: "The previous-version pointer is unusable; nothing can be restored." },
  previous_sidecar_unreadable: { zh: "上一版的签名信息读不出来，无法恢复。", en: "The previous version's signed facts could not be read; nothing can be restored." },
  previous_sidecar_mismatch: { zh: "上一版的签名信息不匹配，无法恢复。", en: "The previous version's signed facts do not match; nothing can be restored." },
  previous_artifact_missing: { zh: "上一版的程序文件不在磁盘上，无法恢复。", en: "The previous version's executable is not on disk; nothing can be restored." }
};

function parseVersion(value: unknown): UpdateVersion | null {
  if (typeof value !== "object" || value === null) return null;
  const record = value as Record<string, unknown>;
  const version = typeof record.version === "string" ? record.version.trim() : "";
  if (version === "") return null;
  return { version, channel: typeof record.channel === "string" && record.channel !== "" ? record.channel : null };
}

function parseUpdateState(value: unknown): UpdateState | null {
  if (typeof value !== "object" || value === null) return null;
  const record = value as Record<string, unknown>;
  return {
    current: parseVersion(record.current),
    previous: parseVersion(record.previous),
    canRollback: record.can_rollback === true,
    rollbackVersion: typeof record.rollback_version === "string" && record.rollback_version !== "" ? record.rollback_version : null,
    reason: typeof record.reason === "string" && record.reason !== "" ? record.reason : null,
    installRoot: typeof record.install_root === "string" && record.install_root !== "" ? record.install_root : null
  };
}

function parsePanelUpdate(value: unknown): PanelUpdate | null {
  if (typeof value !== "object" || value === null) return null;
  const record = value as Record<string, unknown>;
  const state = typeof record.state === "object" && record.state !== null ? (record.state as Record<string, unknown>) : {};
  const update = typeof state.update === "object" && state.update !== null ? (state.update as Record<string, unknown>) : {};
  const lastCheck = typeof update.lastCheck === "object" && update.lastCheck !== null ? (update.lastCheck as Record<string, unknown>) : {};
  const num = (raw: unknown): number | null => (typeof raw === "number" && Number.isFinite(raw) ? raw : null);
  const str = (raw: unknown): string | null => (typeof raw === "string" && raw !== "" ? raw : null);
  return {
    phase: str(update.phase),
    to: str(update.to),
    outcome: str(update.outcome),
    lastResultAtMs: num(update.lastResultAtMs),
    lastCheckAtMs: num(lastCheck.atMs) ?? num(update.lastCheckAtMs)
  };
}

function clock(ms: number | null): string | null {
  if (ms === null || !Number.isFinite(ms)) return null;
  const date = new Date(ms);
  return `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
}

export function DUpdateRollback(props: DUpdateRollbackProps) {
  const tr = useTr();
  const callFetch = props.fetchFn ?? ((input: string, init?: RequestInit) => fetch(input, init));
  const pollMs = typeof props.pollMs === "number" && props.pollMs > 0 ? props.pollMs : 1500;
  const pollCount = typeof props.pollCount === "number" && props.pollCount > 0 ? props.pollCount : 8;
  const alive = useRef(true);
  useEffect(
    () => () => {
      alive.current = false;
    },
    []
  );

  const [state, setState] = useState<UpdateState | null>(null);
  const [stateError, setStateError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [panelUpdate, setPanelUpdate] = useState<PanelUpdate | null>(null);
  const [checkBusy, setCheckBusy] = useState(false);
  const [checkMessage, setCheckMessage] = useState<string | null>(null);
  const [checkError, setCheckError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [rollbackState, setRollbackState] = useState<"idle" | "handed_off" | "switching" | "done" | "failed">("idle");
  const [rollbackMessage, setRollbackMessage] = useState<string | null>(null);
  const [rollbackError, setRollbackError] = useState<string | null>(null);
  const [versionBefore, setVersionBefore] = useState<string | null>(null);
  const [restartOpen, setRestartOpen] = useState(false);
  const [restartBusy, setRestartBusy] = useState(false);
  const [restartDone, setRestartDone] = useState(false);
  const [restartError, setRestartError] = useState<string | null>(null);
  const restartLife = useRef(0);
  const timerRef = useRef<number | null>(null);
  useEffect(
    () => () => {
      if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    },
    []
  );

  const readUpdate = useCallback(async (): Promise<UpdateState | null> => {
    try {
      const response = await callFetch("/api/local/update", { headers: { accept: "application/json" } });
      let body: unknown = null;
      try {
        body = await response.json();
      } catch {
        body = null;
      }
      if (!response.ok) {
        const record = typeof body === "object" && body !== null ? (body as Record<string, unknown>) : {};
        const error = typeof record.error === "string" ? record.error : typeof record.code === "string" ? record.code : `http_${response.status}`;
        setStateError(error);
        return null;
      }
      const parsed = parseUpdateState(body);
      if (parsed === null) {
        setStateError("invalid_response");
        return null;
      }
      setState(parsed);
      setStateError(null);
      return parsed;
    } catch (cause) {
      setStateError(cause instanceof Error && cause.message.trim() !== "" ? cause.message.trim() : "network");
      return null;
    }
  }, [callFetch]);

  const readPanel = useCallback(async () => {
    try {
      const response = await callFetch("/api/panel", { headers: { accept: "application/json" } });
      if (!response.ok) return;
      const body: unknown = await response.json();
      const parsed = parsePanelUpdate(body);
      if (parsed !== null) setPanelUpdate(parsed);
    } catch {
      /* best-effort update status; the version facts above are the truth */
    }
  }, [callFetch]);

  useEffect(() => {
    let live = true;
    setLoading(true);
    void readUpdate().finally(() => {
      if (live) setLoading(false);
    });
    void readPanel();
    return () => {
      live = false;
    };
  }, [readUpdate, readPanel]);

  const recheckLoop = useCallback(
    (beforeVersion: string | null) => {
      let attempt = 0;
      const tick = async () => {
        if (!alive.current) return;
        attempt += 1;
        const next = await readUpdate();
        if (!alive.current) return;
        if (next !== null && beforeVersion !== null && next.current !== null && next.current.version !== beforeVersion) {
          setRollbackState("done");
          setRollbackMessage(
            tr(
              `已切换到 ${next.current.version}。工作区、令牌与群组数据保留；AI 任务不会自动重跑。`,
              `Switched to ${next.current.version}. Workspace, tokens and group data are kept; AI tasks do not re-run.`
            )
          );
          void readPanel();
          return;
        }
        if (attempt >= pollCount) {
          setRollbackState("switching");
          setRollbackMessage(
            tr(
              "正在切换，随后刷新：本机尚未读到新的版本号；页面稍后会自动重新检查，也可以手动刷新。",
              "Switching — it will refresh shortly: the new version is not readable yet; the page re-checks shortly, or refresh manually."
            )
          );
          void readPanel();
          return;
        }
        timerRef.current = window.setTimeout(() => void tick(), pollMs);
      };
      timerRef.current = window.setTimeout(() => void tick(), pollMs);
    },
    [pollCount, pollMs, readPanel, readUpdate, tr]
  );

  const rollback = async () => {
    if (busy) return;
    const beforeVersion = state?.current?.version ?? null;
    setBusy(true);
    setRollbackError(null);
    setRollbackMessage(null);
    setRollbackState("idle");
    setVersionBefore(beforeVersion);
    try {
      const response = await callFetch("/api/local/update/rollback", {
        method: "POST",
        headers: { accept: "application/json", "content-type": "application/json" }
      });
      let body: unknown = null;
      try {
        body = await response.json();
      } catch {
        body = null;
      }
      if (!alive.current) return;
      setBusy(false);
      if (!response.ok) {
        const record = typeof body === "object" && body !== null ? (body as Record<string, unknown>) : {};
        const nested = typeof record.error === "object" && record.error !== null ? (record.error as Record<string, unknown>) : null;
        const code = typeof record.code === "string" ? record.code : typeof nested?.code === "string" ? nested.code : `http_${response.status}`;
        const message =
          typeof record.message === "string"
            ? record.message
            : typeof nested?.message === "string"
              ? nested.message
              : tr("恢复被拒绝；当前版本没有改变。", "Rollback was refused; the current version is unchanged.");
        setRollbackState("failed");
        setRollbackError(`${message} (${code})`);
        return;
      }
      const record = typeof body === "object" && body !== null ? (body as Record<string, unknown>) : {};
      const version = typeof record.version === "string" && record.version !== "" ? record.version : state?.rollbackVersion ?? "";
      setRollbackState("handed_off");
      setRollbackMessage(
        tr(
          `正在切换到 ${version}，随后刷新；桌面应用会重启，工作区、令牌与群组数据保留，AI 任务不会重跑。`,
          `Switching to ${version}, then refreshing; the desktop app restarts, workspace, tokens and group data are kept, and AI tasks do not re-run.`
        )
      );
      recheckLoop(beforeVersion);
    } catch {
      // The service may exit while handing off to the launcher: a network failure here is the
      // expected shape of a rollback in progress, not a failed rollback. Re-check the version.
      if (!alive.current) return;
      setBusy(false);
      setRollbackState("switching");
      setRollbackMessage(
        tr(
          "正在切换，随后刷新：连接被重启中断，本机服务可能已退出；页面会继续检查版本。",
          "Switching, then refreshing: the connection was interrupted by the restart and the local service may have exited; the page keeps checking the version."
        )
      );
      recheckLoop(beforeVersion);
    }
  };

  const checkUpdates = async () => {
    if (checkBusy) return;
    setCheckBusy(true);
    setCheckMessage(null);
    setCheckError(null);
    try {
      const response = await callFetch("/api/panel/update", {
        method: "POST",
        headers: { accept: "application/json", "content-type": "application/json" },
        body: "{}"
      });
      if (!alive.current) return;
      if (!response.ok) {
        setCheckBusy(false);
        setCheckError(tr(`检查更新请求失败（HTTP ${response.status}）。`, `Could not request an update check (HTTP ${response.status}).`));
        return;
      }
      const snapshot = await readLocalSnapshot(callFetch);
      await readPanel();
      if (!alive.current) return;
      setCheckBusy(false);
      setCheckMessage(
        snapshot?.version !== null && snapshot?.version !== undefined
          ? tr(
              `已请求检查更新（当前页面版本 ${snapshot.version}）；结果会显示在更新状态里。`,
              `Update check requested (page version ${snapshot.version}); the result appears in the update status.`
            )
          : tr("已请求检查更新；结果会显示在更新状态里。", "Update check requested; the result appears in the update status.")
      );
    } catch {
      if (!alive.current) return;
      setCheckBusy(false);
      setCheckError(tr("检查更新请求失败：本机服务没有响应。", "Could not request an update check: the local service did not answer."));
    }
  };

  // ── Restart app ────────────────────────────────────────────────────────────────────────────
  const updateInFlight =
    panelUpdate?.phase === "downloading" ||
    panelUpdate?.phase === "verifying" ||
    panelUpdate?.phase === "staged" ||
    panelUpdate?.phase === "applying";
  const restartLocked = restartOpen || restartBusy || restartDone || updateInFlight;

  useEffect(() => {
    const mine = ++restartLife.current;
    setRestartOpen(false);
    setRestartBusy(false);
    setRestartDone(false);
    setRestartError(null);
    return () => {
      if (restartLife.current === mine) restartLife.current += 1;
    };
  }, []);

  const openRestart = () => {
    if (restartLocked) return;
    setRestartError(null);
    setRestartOpen(true);
  };

  const cancelRestart = () => {
    if (restartBusy) return;
    setRestartOpen(false);
    setRestartError(null);
  };

  const confirmRestart = async () => {
    if (props.restartFn === undefined || restartBusy || restartDone) return;
    const mine = restartLife.current;
    setRestartBusy(true);
    setRestartError(null);
    try {
      const text = await props.restartFn();
      if (mine !== restartLife.current) return;
      let restarting: unknown;
      try {
        const parsed: unknown = JSON.parse(text);
        restarting =
          parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)
            ? (parsed as { restarting?: unknown }).restarting
            : undefined;
      } catch {
        restarting = undefined;
      }
      if (restarting !== true) {
        setRestartError(
          tr(
            "没有确认到重启：机器没有返回 restarting: true。",
            "Restart not confirmed: the machine did not answer restarting: true."
          )
        );
        return;
      }
      setRestartOpen(false);
      setRestartDone(true);
      setRestartError(null);
    } catch (cause) {
      if (mine !== restartLife.current) return;
      const detail =
        cause instanceof Error && cause.message.trim() !== "" ? cause.message.trim() : tr("机器没有说明原因。", "The machine gave no reason.");
      setRestartError(tr("没有确认到重启：", "Restart not confirmed: ") + detail);
    } finally {
      if (mine === restartLife.current) setRestartBusy(false);
    }
  };

  const current = state?.current ?? null;
  const previousVersion = previousVersionOf(state);
  const rollbackLabel = previousVersion !== null ? previousVersion : tr("上一版", "the previous version");
  // A rollback just switched this machine to the recorded previous version: the API may still
  // report that same version as `previous`, and offering "restore 2.2.7" while already on 2.2.7
  // is nonsense to read. Treat it as "already on the previous version", never as restorable.
  const sameAsPrevious =
    state?.canRollback === true && current !== null && previousVersion !== null && current.version === previousVersion;
  const restorable = state?.canRollback === true && !sameAsPrevious;
  const reasonText =
    state?.reason !== null && state?.reason !== undefined
      ? REASON_TEXT[state.reason] !== undefined
        ? tr(REASON_TEXT[state.reason]!.zh, REASON_TEXT[state.reason]!.en)
        : state.reason
      : null;
  const checkClock = clock(panelUpdate?.lastCheckAtMs ?? null);
  const resultClock = clock(panelUpdate?.lastResultAtMs ?? null);
  const updateStateText =
    panelUpdate?.phase === "downloading"
      ? tr("正在下载…", "Downloading…")
      : panelUpdate?.phase === "verifying"
        ? tr("正在校验…", "Verifying…")
        : panelUpdate?.phase === "applying"
          ? tr("正在应用…", "Applying…")
          : panelUpdate?.phase === "failed"
            ? tr("最近一次更新失败", "The last update failed")
            : panelUpdate?.outcome === "applied" && panelUpdate.to !== null
              ? tr(`已应用到 ${panelUpdate.to}`, `Applied ${panelUpdate.to}`)
              : panelUpdate?.lastResultAtMs !== null && panelUpdate?.lastResultAtMs !== undefined
                ? tr("已是最新", "Up to date")
                : tr("尚无更新记录", "No update recorded yet");

  return (
    <div className="dup" data-lf-update="true">
      {loading && state === null && stateError === null && (
        <p className="dinv-note" role="status" data-lf-update-loading="true">
          {tr("正在读取版本与更新状态…", "Reading version and update state…")}
        </p>
      )}
      {stateError !== null && (
        <p className="dinv-error" role="alert" data-lf-update-read-error="true">
          {tr("无法读取本机版本信息：", "Could not read the local version facts: ")}
          {stateError}
        </p>
      )}
      <section className="dinv-card" data-lf-update-section="current" aria-labelledby="dup-current-title">
        <div className="dinv-card-head">
          <div>
            <h2 id="dup-current-title">{tr("当前版本", "Current version")}</h2>
            <p className="dinv-sub">
              {tr("这台电脑上安装的版本。", "The version installed on this computer.")}
            </p>
          </div>
          {current?.channel !== null && current?.channel !== undefined && (
            <span className="dinv-tag">
              {current.channel === "canary"
                ? tr("测试版 (canary)", "Test build (canary)")
                : current.channel === "stable"
                  ? tr("稳定版", "Stable")
                  : current.channel}
            </span>
          )}
        </div>
        <div className="dup-version-row">
          <span className="dup-version" data-lf-update-current="true">
            {current?.version ?? (loading ? tr("读取中…", "Reading…") : tr("未知", "Unknown"))}
          </span>
          <span className="dup-version-sub" data-lf-update-status="true">
            {updateStateText}
            {checkClock !== null && ` · ${tr("上次检查", "Last check")} ${checkClock}`}
            {resultClock !== null && ` · ${tr("最近结果", "Last result")} ${resultClock}`}
          </span>
        </div>
        <p className="dinv-note">
          {tr("检查更新通常需要几秒；更新失败会自动回到上一版。", "An update check usually takes a few seconds; a failed update returns to the previous version automatically.")}
        </p>
        <div className="dup-actions">
          <button type="button" className="dh-btn" data-lf-update-check="true" disabled={checkBusy} onClick={() => void checkUpdates()}>
            {checkBusy ? tr("正在请求检查…", "Requesting…") : tr("检查更新", "Check for updates")}
          </button>
          {checkMessage !== null && (
            <span className="dinv-status" role="status" data-lf-update-check-message="true">
              {checkMessage}
            </span>
          )}
          {checkError !== null && (
            <span className="dinv-error" role="alert" data-lf-update-check-error="true">
              {checkError}
            </span>
          )}
        </div>
      </section>

      {restorable ? (
        <section className="dinv-card" data-lf-update-section="rollback" aria-labelledby="dup-rollback-title">
          <div className="dinv-card-head">
            <div>
              <h2 id="dup-rollback-title">{tr("回到上一版", "Back to the previous version")}</h2>
              <p className="dinv-sub">
                {tr(
                  "恢复会重启桌面应用。工作区、令牌与群组数据保留；AI 任务不会自动重跑。",
                  "Restoring restarts the desktop app. Workspace, tokens and group data are kept; AI tasks do not re-run."
                )}
              </p>
            </div>
            <span className="dinv-tag">{tr("可恢复", "Restorable")}</span>
          </div>
          <div className="dup-version-row">
            <span className="dup-version" data-lf-update-previous="true">
              {previousVersion ?? tr("上一版", "the previous version")}
            </span>
            <span className="dup-version-sub" data-lf-update-rollback-version={state.rollbackVersion ?? ""}>
              {tr(`上一版仍在，可恢复到 ${rollbackLabel}`, `The previous version is still here and can be restored (${rollbackLabel})`)}
            </span>
          </div>
          <div className="dup-actions">
            <button
              type="button"
              className="dh-btn ink"
              data-lf-update-rollback="true"
              disabled={busy}
              title={previousVersion !== null ? tr(`恢复到 ${previousVersion}`, `Restore ${previousVersion}`) : undefined}
              onClick={() => void rollback()}
            >
              {busy ? tr("正在请求恢复…", "Requesting restore…") : tr("恢复到上一版", "Restore previous version")}
            </button>
            <span className="dinv-status" role="status" data-lf-update-message={rollbackState} data-lf-update-message-text="true">
              {rollbackMessage}
            </span>
          </div>
          {rollbackError !== null && (
            <p className="dinv-error" role="alert" data-lf-update-error="true">
              {rollbackError}
            </p>
          )}
          <p className="dinv-note" data-lf-update-record="true">
            {tr(
              "恢复只切换程序版本；任务记录、令牌、群组数据和工作区都保留。如果有 AI 任务正在运行，请先在桌面托盘用 Stop AI Work 停止。",
              "Restore only switches the program version; task records, tokens, group data and the workspace are kept. If AI work is running, stop it first from the desktop tray with Stop AI Work."
            )}
          </p>
        </section>
      ) : (
        <section className="dinv-card" data-lf-update-section="rollback" aria-labelledby="dup-rollback-title">
          <div className="dinv-card-head">
            <div>
              <h2 id="dup-rollback-title">{tr("回到上一版", "Back to the previous version")}</h2>
              <p className="dinv-sub" data-lf-update-reason={sameAsPrevious ? "same_version" : state?.reason ?? ""}>
                {sameAsPrevious
                  ? tr(
                      "当前已经是记录中的上一版，暂时没有其他版本可恢复。",
                      "This is already the recorded previous version; there is no other version to restore right now."
                    )
                  : reasonText ?? (loading ? tr("读取中…", "Reading…") : tr("没有可恢复的上一版。", "There is no previous version to restore."))}
              </p>
            </div>
            <span className="dinv-tag">{sameAsPrevious ? tr("已是上一版", "Already on the previous version") : tr("不可恢复", "Not restorable")}</span>
          </div>
          {(rollbackMessage !== null || rollbackError !== null) && (
            <>
              {rollbackMessage !== null && (
                <div className="dup-actions">
                  <span className="dinv-status" role="status" data-lf-update-message={rollbackState} data-lf-update-message-text="true">
                    {rollbackMessage}
                  </span>
                </div>
              )}
              {rollbackError !== null && (
                <p className="dinv-error" role="alert" data-lf-update-error="true">
                  {rollbackError}
                </p>
              )}
            </>
          )}
        </section>
      )}
      {props.restartFn !== undefined && (
        <section className="dinv-card" data-lf-update-section="restart" aria-labelledby="dup-restart-title">
          <div className="dinv-card-head">
            <div>
              <h2 id="dup-restart-title">{tr("重启应用", "Restart app")}</h2>
              <p className="dinv-sub">
                {tr(
                  "重启会中断这台电脑上的终端、浏览器页面和进行中的 AI 任务；建议在任务结束后操作。",
                  "Restarting interrupts terminals, browser pages and in-progress AI tasks on this computer; do this after tasks finish."
                )}
              </p>
            </div>
            <button
              type="button"
              className="dh-btn"
              data-lf-update-restart="true"
              disabled={restartLocked}
              onClick={openRestart}
            >
              {restartBusy ? tr("正在请求重启…", "Requesting restart…") : tr("重启应用", "Restart app")}
            </button>
          </div>
          {restartOpen && !restartDone && (
            <div className="d-machine-confirm" role="status" aria-live="polite" data-lf-update-restart-panel="true">
              <p className="d-machine-warn" data-lf-update-restart-warning="true">
                {tr(
                  "重启会中断这台电脑上的终端、浏览器页面和进行中的 AI 任务；建议在任务结束后操作。",
                  "Restarting interrupts terminals, browser pages and in-progress AI tasks on this computer; do this after tasks finish."
                )}
              </p>
              <div className="d-machine-actions">
                <button
                  type="button"
                  className="dh-btn ink"
                  data-lf-update-restart-confirm="true"
                  disabled={restartBusy}
                  onClick={() => void confirmRestart()}
                >
                  {restartBusy ? tr("正在请求重启…", "Requesting restart…") : tr("确认重启", "Confirm restart")}
                </button>
                <button
                  type="button"
                  className="dh-btn"
                  data-lf-update-restart-cancel="true"
                  disabled={restartBusy}
                  onClick={cancelRestart}
                >
                  {tr("取消", "Cancel")}
                </button>
              </div>
            </div>
          )}
          {restartError !== null && (
            <p className="dinv-error" role="alert" data-lf-update-restart-error="true">
              {restartError}
            </p>
          )}
          {restartDone && (
            <p className="dinv-note" role="status" data-lf-update-restart-status="true">
              {tr(
                "已请求重启；应用恢复后需要刷新页面。",
                "Restart requested; refresh this page once the app is back."
              )}
            </p>
          )}
        </section>
      )}
      {versionBefore !== null && rollbackState === "switching" && (
        <p className="dinv-note" role="status" data-lf-update-switching="true">
          {tr(`切换前版本：${versionBefore}。`, `Version before the switch: ${versionBefore}.`)}
        </p>
      )}
    </div>
  );
}

function previousVersionOf(state: UpdateState | null): string | null {
  if (state === null) return null;
  return state.previous?.version ?? state.rollbackVersion;
}

export default DUpdateRollback;
