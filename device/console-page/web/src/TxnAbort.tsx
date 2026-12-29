import { useId, useState } from "react";
import { deviceLocalPanelToken, isLocalScope } from "./deviceLocal";
import { fetchWithTimeout } from "./net/timeouts";
import { ErrorLine } from "./ui/ErrorLine";
import { tr, useTr } from "./local/locale";

/**
 * G3 (panel-retirement design §2): the Owner recovery abort for one working transaction, as the
 * device-local page's two-press confirm. The first press POSTs to the retained panel endpoint
 * (`POST /api/panel/txns/:id/abort`, loopback + panel token), which answers its confirmation
 * page and ends nothing; only the second, deliberate press sends `confirm=yes`. The device
 * writes the authorization audit row durably before it touches the registry, so the audit
 * still precedes the termination exactly as the old panel form's did — this component only
 * sequences the two presses; it invents no audit line of its own.
 *
 * Remote (console-served) context renders nothing: the endpoint is loopback-only and needs
 * this boot's panel token, neither of which a remote console page has, so inviting the click
 * there could only refuse. The abort stays available on the device-local page, and the
 * transaction's author keeps the MCP `txn.abort` door.
 */

type Stage = "idle" | "asking" | "pending" | "done" | "refused";

export const PANEL_TOKEN_HEADER = "x-summrise-panel";

export interface TxnAbortProps {
  /** The working transaction's id, as the spine recorded it. */
  txnId: string;
  /** True only in device-local context; false renders nothing (see the header note). */
  enabled: boolean;
  /** Test seam; defaults to the global fetch. */
  fetchFn?: (input: string, init?: RequestInit) => Promise<Response>;
  /** Test seam; defaults to the bootstrapped panel token. */
  getToken?: () => string | null;
}

/// The default door for the abort write: the global fetch, bounded as a write (it cannot be
/// retried blindly). Module level, so a render does not hand effects a new function identity.
const panelWrite: (input: string, init?: RequestInit) => Promise<Response> = (input, init) =>
  fetchWithTimeout(input, init, "write");

export function TxnAbort({ txnId, enabled, fetchFn = panelWrite, getToken = deviceLocalPanelToken }: TxnAbortProps) {
  const t = useTr();
  const hintId = useId();
  const [stage, setStage] = useState<Stage>("idle");
  const [error, setError] = useState<string | null>(null);

  if (!enabled) return null;

  const post = async (confirm: boolean): Promise<Response | null> => {
    const token = getToken();
    // The local-first entry has no panel token: the loopback page gate is the proof, so the abort
    // is posted with no header there. The legacy console-served page keeps its token requirement.
    if ((token === null || token === "") && !isLocalScope()) {
      setError(
        tr(
          "面板令牌尚不可用；请重新加载页面以创建令牌。",
          "The panel token is not available yet; reload the page to create one."
        )
      );
      setStage("refused");
      return null;
    }
    setStage("pending");
    setError(null);
    try {
      const response = await fetchFn(`/api/panel/txns/${encodeURIComponent(txnId)}/abort`, {
        method: "POST",
        headers: {
          ...(token ? { [PANEL_TOKEN_HEADER]: token } : {}),
          "content-type": "application/x-www-form-urlencoded",
        },
        body: confirm ? "confirm=yes" : "",
      });
      if (!response.ok) {
        setError(
          tr(
            `机器拒绝了中止请求（HTTP ${response.status}）。本次点击没有结束任何内容；请重新加载“活动”以查看当前记录。`,
            `The machine refused the abort (HTTP ${response.status}). Nothing was ended by this press; reload Activity to see the current record.`
          )
        );
        setStage("refused");
        return null;
      }
      return response;
    } catch {
      setError(
        tr(
          "中止请求未到达机器。本次点击没有结束任何内容。请检查连接后重试。",
          "The abort request did not reach the machine. Nothing was ended by this press. Check the connection and try again."
        )
      );
      setStage("refused");
      return null;
    }
  };

  const ask = async () => {
    // First press: the device answers its confirmation page and ends nothing.
    if ((await post(false)) !== null) setStage("asking");
  };

  const confirmAbort = async () => {
    // Second press: only now does `confirm=yes` ride, and the device audits before it ends.
    if ((await post(true)) !== null) setStage("done");
  };

  if (stage === "done") {
    return (
      <p className="txn-abort-done" role="status">
        {t(
          "事务已中止——工作记录已结束。已经完成的工作不会被撤销。",
          "Transaction aborted — the working record is ended. Work already done is not undone."
        )}
      </p>
    );
  }

  return (
    <div className="txn-abort">
      <p className="hint" id={hintId}>
        {stage === "asking"
          ? t(
              "机器要求确认：中止会结束此工作记录。它不会撤销已经完成的工作。",
              "The machine asks to confirm: aborting ends this working record. It does not undo work already done."
            )
          : t(
              "结束此工作事务记录。它不会撤销已经完成的工作。",
              "Ends this working transaction record. It does not undo work already done."
            )}
      </p>
      {stage === "asking" ? (
        <>
          <button type="button" className="danger" aria-describedby={hintId} onClick={() => void confirmAbort()}>
            {t("中止事务", "Abort transaction")}
          </button>
          <button type="button" onClick={() => { setStage("idle"); setError(null); }}>
            {t("保持运行", "Keep it running")}
          </button>
        </>
      ) : (
        <button
          type="button"
          className="danger"
          aria-describedby={hintId}
          disabled={stage === "pending"}
          onClick={() => void ask()}
        >
          {t("中止事务", "Abort transaction")}
        </button>
      )}
      {error !== null && (
        <ErrorLine>
          {error}
        </ErrorLine>
      )}
    </div>
  );
}
