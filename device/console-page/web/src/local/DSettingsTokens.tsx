/**
 * Settings → 高级: the token list (local install token file/command + the group's fleet tokens
 * with revoke). It is the "令牌列表与撤销" card of the advanced settings, reusing the hostless
 * token read/revoke APIs; minting invites lives on 设置 → AI 接入 (DInviteAccess).
 */
import { useEffect, useRef, useState } from "react";
import { useTr } from "./locale";
import { copyText } from "./clipboard";
import { readHostlessTokens, revokeFleetToken, type FetchLike } from "../localApi";
import type { HostlessToken } from "./localGroupModel";

export type DSettingsTokensProps = {
  joined: boolean;
  thisId: string;
  fetchFn?: FetchLike;
  tokenFile: string | null;
  tokenCommand: string | null;
  onOpenAccess: () => void;
  onChanged?: () => void;
};

function clock(ms: number | null): string | null {
  if (ms === null || !Number.isFinite(ms)) return null;
  const date = new Date(ms);
  return `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
}

export function DSettingsTokens(props: DSettingsTokensProps) {
  const tr = useTr();
  const callFetch = props.fetchFn ?? ((input: string, init?: RequestInit) => fetch(input, init));
  const alive = useRef(true);
  useEffect(
    () => () => {
      alive.current = false;
    },
    []
  );
  const [tokens, setTokens] = useState<HostlessToken[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tick, setTick] = useState(0);
  const [revoking, setRevoking] = useState<string | null>(null);
  const [revokeError, setRevokeError] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  useEffect(() => {
    if (!props.joined) {
      setTokens(null);
      setError(null);
      return;
    }
    let live = true;
    void readHostlessTokens(callFetch).then((result) => {
      if (!live) return;
      if (result.kind === "ok") {
        setTokens(result.value.tokens);
        setError(null);
      } else {
        setError(result.kind === "failed" ? result.reason || String(result.status) : tr("群组令牌列表不可用。", "The group token list is unavailable."));
      }
    });
    return () => {
      live = false;
    };
  }, [callFetch, props.joined, props.thisId, tick, tr]);
  const copy = async (key: string, text: string) => {
    if (text === "") return;
    if (await copyText(text)) {
      setCopied(key);
      window.setTimeout(() => {
        if (alive.current) setCopied((current) => (current === key ? null : current));
      }, 2500);
    }
  };
  const revoke = async (token: HostlessToken) => {
    if (revoking !== null) return;
    setRevokeError(null);
    setRevoking(token.id);
    const result = await revokeFleetToken(token.id, callFetch);
    if (!alive.current) return;
    setRevoking(null);
    if (result.kind === "ok") {
      setTick((value) => value + 1);
      props.onChanged?.();
      return;
    }
    setRevokeError(result.kind === "failed" ? result.reason || tr("撤销失败。", "Revoke failed.") : tr("撤销失败。", "Revoke failed."));
  };
  const visible = tokens === null ? [] : tokens.filter((token) => !token.revoked);

  return (
    <section className="dinv-card" data-lf-tokens-card="true" aria-labelledby="ds-tokens-title">
      <div className="dinv-card-head">
        <div>
          <h2 id="ds-tokens-title">{tr("令牌", "Tokens")}</h2>
          <p className="dinv-sub">
            {tr(
              "令牌相当于 AI 的钥匙，只交给信任的客户端；不再使用时在这里或「AI 接入」里撤销。",
              "A token is the AI's key — give it only to clients you trust and revoke it here or in AI access when it is no longer used."
            )}
          </p>
        </div>
        <button type="button" className="dh-btn" data-lf-tokens-open-access="true" onClick={props.onOpenAccess}>
          {tr("接入与邀请 →", "Invites & access →")}
        </button>
      </div>
      <dl className="ds-facts">
        <div>
          <dt>{tr("本机令牌文件", "Local token file")}</dt>
          <dd>
            {props.tokenFile !== null && props.tokenFile !== "" ? (
              <code data-lf-tokens-local-file="true">{props.tokenFile}</code>
            ) : (
              <span className="dinv-muted">{tr("尚未读取到", "Not read yet")}</span>
            )}
          </dd>
        </div>
        <div>
          <dt>{tr("读取令牌的命令", "Token command")}</dt>
          <dd>
            {props.tokenCommand !== null && props.tokenCommand !== "" ? (
              <>
                <code data-lf-tokens-local-command="true">{props.tokenCommand}</code>{" "}
                <button type="button" className="dinv-mini" data-lf-tokens-copy-command="true" onClick={() => void copy("command", props.tokenCommand ?? "")}>
                  {copied === "command" ? tr("已复制", "Copied") : tr("复制", "Copy")}
                </button>
              </>
            ) : (
              <span className="dinv-muted">{tr("尚未读取到", "Not read yet")}</span>
            )}
          </dd>
        </div>
      </dl>
      <div className="dinv-tokens" data-lf-tokens-list-wrap="true">
        <div className="dinv-tokens-head">
          <h3>{tr("群组接入令牌", "Group AI tokens")}</h3>
          {props.joined && (
            <button type="button" className="dinv-mini" data-lf-tokens-refresh="true" onClick={() => setTick((value) => value + 1)}>
              {tr("刷新", "Refresh")}
            </button>
          )}
        </div>
        {!props.joined ? (
          <p className="dinv-note" data-lf-tokens-needs-group="true">
            {tr("加入群组后可管理群组接入令牌；本机令牌仍可用于本机 AI。", "Group tokens can be managed after joining a group; the local token still works for this machine's AI.")}
          </p>
        ) : error !== null ? (
          <p className="dinv-error" role="status" data-lf-tokens-error="true">
            {tr("无法读取令牌列表：", "The token list could not be read: ")}
            {error}
          </p>
        ) : tokens === null ? (
          <p className="dinv-note" role="status" data-lf-tokens-loading="true">
            {tr("读取中…", "Reading…")}
          </p>
        ) : visible.length === 0 ? (
          <p className="dinv-note" data-lf-tokens-empty="true">
            {tr("这台机器当前没有群组接入令牌。", "This machine has no group AI tokens right now.")}
          </p>
        ) : (
          <ul className="dinv-token-list" data-lf-token-list="true">
            {visible.map((token) => (
              <li key={token.id} className="dinv-token-row" data-lf-token-row={token.id}>
                <div className="dinv-token-main">
                  <span className="dinv-token-name" data-lf-token-name="true">
                    {token.name}
                  </span>
                  <span className="dinv-token-meta">
                    {token.deviceIds.length === 1 && token.deviceIds[0] === props.thisId
                      ? tr("仅本机 · 标准工具", "this machine only · standard tools")
                      : token.deviceIds.length === 0
                        ? tr("仅本机", "this machine only")
                        : tr(`${token.deviceIds.length} 台机器`, `${token.deviceIds.length} machines`)}
                    {token.expiresMs !== null
                      ? ` · ${tr(`到期 ${clock(token.expiresMs) ?? ""}`, `expires ${clock(token.expiresMs) ?? ""}`)}`
                      : ` · ${tr("无到期时间", "no expiry")}`}
                  </span>
                </div>
                <button
                  type="button"
                  className="dh-btn"
                  data-lf-tokens-revoke={token.id}
                  disabled={revoking !== null}
                  onClick={() => void revoke(token)}
                >
                  {revoking === token.id ? tr("撤销中…", "Revoking…") : tr("撤销", "Revoke")}
                </button>
              </li>
            ))}
          </ul>
        )}
        {revokeError !== null && (
          <p className="dinv-error" role="alert" data-lf-tokens-revoke-error="true">
            {revokeError}
          </p>
        )}
      </div>
    </section>
  );
}

export default DSettingsTokens;
