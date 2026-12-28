/**
 * AI 接入 settings panel (2026-12-27): the page is the access entry point.
 *
 *  1. 本机 AI / 连接 DSH — one button copies the complete DSH MCP configuration the device builds
 *     (`POST /api/local/connect`). The plaintext token is never rendered inline; on failure the
 *     manual endpoint + token command are offered as the fallback.
 *  2. 接入别人 — while joined, mint a short-lived fleet token scoped to this device and the pinned
 *     core tools (30 minutes, non-destructive); show the short invite code, copy the complete DSH
 *     config, optionally show the same payload as a QR code, and list/revoke this device's tokens.
 *  3. 手动配置 MCP — collapsed endpoints + token file/command for clients that cannot use the
 *     one-button copy.
 *  4. Approval/emergency-stop note — this build has no approval card; stop/resume lives in the
 *     desktop tray or scripts/operator-stop.
 *
 * No approval policy editor is rendered here (the product path has no approval UI).
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTr } from "./locale";
import { copyText } from "./clipboard";
import { encodeQrSvg } from "./qr";
import { PINNED_PROFILES, readAccessClients, type AccessClient } from "./accessApi";
import {
  mintFleetToken,
  readHostlessTokens,
  revokeFleetToken,
  type FetchLike
} from "../localApi";
import type { HostlessToken } from "./localGroupModel";

export type DInviteAccessProps = {
  fetchFn?: FetchLike;
  joined: boolean;
  groupName: string | null;
  groupEndpoint: string;
  localEndpoint: string;
  tokenFile: string | null;
  tokenCommand: string | null;
  thisId: string;
  thisName: string;
  onChanged?: () => void;
};

type Invite = {
  code: string;
  name: string;
  token: string;
  tokenId: string | null;
  expiresAtMs: number;
  clientId: string;
};

const INVITE_CODE_ALPHABET = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const INVITE_TTL_S = 1800;

/** `smr-inv-XXXX-XXXX`: a short identification code (not the credential). */
export function makeInviteCode(): string {
  let bytes: Uint8Array;
  if (typeof crypto !== "undefined" && typeof crypto.getRandomValues === "function") {
    bytes = new Uint8Array(8);
    crypto.getRandomValues(bytes);
  } else {
    bytes = Uint8Array.from({ length: 8 }, () => Math.floor(Math.random() * 256));
  }
  let out = "";
  for (let i = 0; i < 8; i++) out += INVITE_CODE_ALPHABET[(bytes[i] ?? 0) % INVITE_CODE_ALPHABET.length];
  return `smr-inv-${out.slice(0, 4)}-${out.slice(4)}`;
}

/** The client id sent by an invite: `invite-<sanitized code>` within the contract charset. */
export function inviteClientId(code: string): string {
  const clean = code.toLowerCase().replace(/[^a-z0-9._-]/g, "");
  return `invite-${clean}`.slice(0, 64);
}

/** The `summrise://invite` payload encoded by the optional QR code (no public URL). */
export function inviteQrPayload(invite: Pick<Invite, "code" | "name" | "token">, endpoint: string): string {
  return (
    `summrise://invite?code=${encodeURIComponent(invite.code)}` +
    `&endpoint=${encodeURIComponent(endpoint)}` +
    `&token=${encodeURIComponent(invite.token)}` +
    `&name=${encodeURIComponent(invite.name)}`
  );
}

/** The complete DSH MCP entry for an invite: endpoint, short-lived bearer, identity headers. */
export function inviteDshConfig(invite: Pick<Invite, "code" | "name" | "token" | "expiresAtMs" | "clientId">, endpoint: string): string {
  const expires = formatExpiry(invite.expiresAtMs);
  return [
    `# Summrise invite ${invite.code} · ${invite.name}`,
    `# 范围：仅本机 · 标准工具 · 30 分钟内有效（至 ${expires}）；可随时在本机页面撤销。`,
    `# Scope: this machine only · standard tools · valid for 30 minutes (until ${expires}); revoke on this machine's page.`,
    `# 来源 / Source: ${invite.name} · 客户端自报的名称只作补充 / the self-reported client name is supplementary.`,
    `- id: mcp-summrise-invite`,
    `  name: '@deepseek-ai/dsh-mcp-client'`,
    `  config:`,
    `    serverName: summrise`,
    `    transport: streamable-http`,
    `    url: ${endpoint}`,
    `    headers:`,
    `      Authorization: 'Bearer ${invite.token}'`,
    `      X-Summrise-Client-Id: ${invite.clientId}`,
    `      X-Summrise-Client-Name: DSH`,
    `    toolLoading: on-demand`,
    `    toolCallTimeoutMs: 120000`,
    ``
  ].join("\n");
}

function formatExpiry(ms: number): string {
  const date = new Date(ms);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function errorSentence(cause: unknown): string {
  if (cause instanceof Error && cause.message.trim() !== "") return cause.message.trim();
  return String(cause ?? "");
}

export function DInviteAccess(props: DInviteAccessProps) {
  const tr = useTr();
  const { fetchFn, joined, groupName, groupEndpoint, localEndpoint, tokenFile, tokenCommand, thisId, thisName } = props;
  const callFetch = fetchFn ?? ((input: string, init?: RequestInit) => fetch(input, init));

  // ── copy feedback (one key at a time; cleared after 2.5s) ──────────────────────────────────
  const [copied, setCopied] = useState<string | null>(null);
  const copyTimer = useRef<number | null>(null);
  useEffect(
    () => () => {
      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
    },
    []
  );
  const flashCopied = useCallback((key: string) => {
    setCopied(key);
    if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
    copyTimer.current = window.setTimeout(() => setCopied(null), 2500);
  }, []);
  const copy = useCallback(
    async (key: string, text: string) => {
      if (text === "") return false;
      const ok = await copyText(text);
      if (ok) flashCopied(key);
      return ok;
    },
    [flashCopied]
  );

  // ── 1) Connect DSH: POST /api/local/connect, copy `config`, never render the token ────────
  const [connectBusy, setConnectBusy] = useState(false);
  const [connectState, setConnectState] = useState<"idle" | "copied" | "failed">("idle");
  const [connectError, setConnectError] = useState<string | null>(null);
  const [connectEndpoint, setConnectEndpoint] = useState<string | null>(null);
  const alive = useRef(true);
  useEffect(
    () => () => {
      alive.current = false;
    },
    []
  );
  const connectDsh = async () => {
    if (connectBusy) return;
    setConnectBusy(true);
    setConnectError(null);
    setConnectState("idle");
    try {
      const response = await callFetch("/api/local/connect", {
        method: "POST",
        headers: { accept: "application/json", "content-type": "application/json" },
        body: "{}"
      });
      let body: unknown = null;
      try {
        body = await response.json();
      } catch {
        body = null;
      }
      const record = typeof body === "object" && body !== null ? (body as Record<string, unknown>) : {};
      const config = typeof record.config === "string" ? record.config : "";
      const endpoint = typeof record.endpoint === "string" ? record.endpoint : "";
      if (!response.ok || config === "") {
        const code = typeof record.error === "string" ? record.error : `http_${response.status}`;
        if (!alive.current) return;
        setConnectBusy(false);
        setConnectState("failed");
        setConnectError(code);
        return;
      }
      const ok = await copyText(config);
      if (!alive.current) return;
      setConnectBusy(false);
      setConnectEndpoint(endpoint !== "" ? endpoint : localEndpoint);
      if (ok) {
        setConnectState("copied");
        flashCopied("config");
      } else {
        setConnectState("failed");
        setConnectError("copy_unavailable");
      }
    } catch (cause) {
      if (!alive.current) return;
      setConnectBusy(false);
      setConnectState("failed");
      setConnectError(errorSentence(cause) || "network");
    }
  };

  // ── AI clients list (read-only; labels + connection state; no profile editor here) ────────
  const [clients, setClients] = useState<AccessClient[] | null>(null);
  const [clientsError, setClientsError] = useState(false);
  const [clientsTick, setClientsTick] = useState(0);
  useEffect(() => {
    let live = true;
    void readAccessClients(callFetch).then((result) => {
      if (!live) return;
      if (result.kind === "ok") {
        setClients(result.value.clients);
        setClientsError(false);
      } else {
        setClientsError(true);
      }
    });
    return () => {
      live = false;
    };
  }, [callFetch, clientsTick, joined, thisId]);

  // ── 2) Invite someone: mint a short-lived, device-scoped, core-tools fleet token ──────────
  const [inviteName, setInviteName] = useState("");
  const [minting, setMinting] = useState(false);
  const [inviteError, setInviteError] = useState<string | null>(null);
  const [invite, setInvite] = useState<Invite | null>(null);
  const [showQr, setShowQr] = useState(false);
  const [inviteCopied, setInviteCopied] = useState(false);
  useEffect(() => {
    setInvite(null);
    setShowQr(false);
    setInviteError(null);
    setInviteCopied(false);
  }, [joined, thisId]);

  const mint = async () => {
    if (minting) return;
    const name = inviteName.trim();
    if (name === "") {
      setInviteError(tr("请填写接入对象（例如：李工的 DSH）。", "Enter who this invite is for (for example: Li's DSH)."));
      return;
    }
    if (name.length > 80) {
      setInviteError(tr("接入对象不能超过 80 个字符。", "The invite name must be at most 80 characters."));
      return;
    }
    setMinting(true);
    setInviteError(null);
    setInvite(null);
    setShowQr(false);
    setInviteCopied(false);
    const result = await mintFleetToken(
      { name, deviceIds: [thisId], tools: [...PINNED_PROFILES.core], allowDestructive: false, expiresInS: INVITE_TTL_S },
      callFetch
    );
    if (!alive.current) return;
    setMinting(false);
    if (result.kind !== "ok") {
      const reason = result.kind === "failed" ? result.reason : tr("群组令牌服务在这个版本不可用。", "The group token service is unavailable in this build.");
      setInviteError(reason || tr("生成接入邀请失败。", "Could not create the invite."));
      return;
    }
    const body = result.value as { token?: unknown; token_record?: unknown; token_id?: unknown } | null;
    const token = body !== null && typeof body.token === "string" ? body.token : "";
    if (token === "") {
      setInviteError(tr("服务器没有返回接入令牌。", "The server returned no invite token."));
      return;
    }
    const record =
      body !== null && typeof body.token_record === "object" && body.token_record !== null
        ? (body.token_record as Record<string, unknown>)
        : {};
    const tokenId =
      typeof record.id === "string" && record.id !== ""
        ? record.id
        : body !== null && typeof body.token_id === "string" && body.token_id !== ""
          ? body.token_id
          : null;
    const code = makeInviteCode();
    const expiresAtMs = Date.now() + INVITE_TTL_S * 1000;
    setInvite({ code, name, token, tokenId, expiresAtMs, clientId: inviteClientId(code) });
    setInviteName("");
    setTokensTick((value) => value + 1);
    setClientsTick((value) => value + 1);
    props.onChanged?.();
  };

  const inviteConfig = useMemo(
    () => (invite === null ? "" : inviteDshConfig(invite, groupEndpoint)),
    [invite, groupEndpoint]
  );
  const inviteQr = useMemo(() => {
    if (invite === null || !showQr) return null;
    const payload = inviteQrPayload(invite, groupEndpoint);
    const svg = encodeQrSvg(payload, { moduleSize: 4, margin: 3, label: tr("接入二维码", "Invite QR code") });
    return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
  }, [invite, showQr, groupEndpoint, tr]);

  const copyInvite = async () => {
    if (invite === null) return;
    const ok = await copy("invite", inviteConfig);
    if (ok) setInviteCopied(true);
  };

  // ── This device's active tokens: readHostlessTokens + revokeFleetToken ────────────────────
  const [tokens, setTokens] = useState<HostlessToken[] | null>(null);
  const [tokensError, setTokensError] = useState<string | null>(null);
  const [tokensTick, setTokensTick] = useState(0);
  const [revoking, setRevoking] = useState<string | null>(null);
  const [revokeError, setRevokeError] = useState<string | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  useEffect(() => {
    if (!joined) {
      setTokens(null);
      setTokensError(null);
      return;
    }
    let live = true;
    void readHostlessTokens(callFetch).then((result) => {
      if (!live) return;
      if (result.kind === "ok") {
        setTokens(result.value.tokens);
        setTokensError(null);
      } else {
        setTokensError(result.kind === "failed" ? result.reason || String(result.status) : tr("群组令牌列表不可用。", "The group token list is unavailable."));
      }
    });
    return () => {
      live = false;
    };
  }, [callFetch, joined, thisId, tokensTick]);
  useEffect(() => {
    const timer = window.setInterval(() => setNowMs(Date.now()), 30_000);
    return () => window.clearInterval(timer);
  }, []);
  const activeTokens = useMemo(() => {
    if (tokens === null) return [];
    return tokens.filter((token) => {
      if (token.revoked) return false;
      if (!token.deviceIds.includes(thisId)) return false;
      if (token.expiresMs !== null && token.expiresMs <= nowMs) return false;
      return true;
    });
  }, [tokens, thisId, nowMs]);

  const revoke = async (token: HostlessToken) => {
    if (revoking !== null) return;
    setRevokeError(null);
    setRevoking(token.id);
    const result = await revokeFleetToken(token.id, callFetch);
    if (!alive.current) return;
    setRevoking(null);
    if (result.kind === "ok") {
      if (invite !== null && invite.tokenId === token.id) {
        setInvite(null);
        setShowQr(false);
        setInviteCopied(false);
      }
      setTokensTick((value) => value + 1);
      setClientsTick((value) => value + 1);
      props.onChanged?.();
      return;
    }
    setRevokeError(result.kind === "failed" ? result.reason || tr("撤销失败。", "Revoke failed.") : tr("撤销失败。", "Revoke failed."));
  };

  const revokeCurrentInvite = async () => {
    if (invite === null || invite.tokenId === null || revoking !== null) return;
    setRevokeError(null);
    setRevoking(invite.tokenId);
    const result = await revokeFleetToken(invite.tokenId, callFetch);
    if (!alive.current) return;
    setRevoking(null);
    if (result.kind === "ok") {
      setInvite(null);
      setShowQr(false);
      setInviteCopied(false);
      setTokensTick((value) => value + 1);
      setClientsTick((value) => value + 1);
      props.onChanged?.();
      return;
    }
    setRevokeError(result.kind === "failed" ? result.reason || tr("撤销失败。", "Revoke failed.") : tr("撤销失败。", "Revoke failed."));
  };

  const manualEndpoint = connectEndpoint ?? localEndpoint;

  return (
    <div className="dinv" data-lf-invite-access="true" data-lf-invite-joined={joined ? "true" : "false"}>
      {/* ── 1) This machine AI / connect DSH ─────────────────────────────────────────────── */}
      <section className="dinv-card" data-lf-invite-section="dsh" aria-labelledby="dinv-dsh-title">
        <div className="dinv-card-head">
          <div>
            <h2 id="dinv-dsh-title">{tr("本机 AI · 连接 DSH", "This machine AI · Connect DSH")}</h2>
            <p className="dinv-sub">
              {tr(
                "把这份机器上 DSH 的 MCP 接入配置复制到 DSH 的档案里；连接后任务会出现在「工作台」。",
                "Copy this machine's DSH MCP entry into the DSH profile; tasks then appear on the Workbench."
              )}
            </p>
          </div>
          <span className="dinv-tag">{tr("本机", "This machine")}</span>
        </div>
        <div className="dinv-connect-row">
          <button
            type="button"
            className="dh-btn ink"
            data-lf-invite-connect-copy="true"
            disabled={connectBusy}
            onClick={() => void connectDsh()}
          >
            {connectBusy ? tr("正在生成…", "Preparing…") : tr("复制 DSH 接入配置", "Copy DSH connection")}
          </button>
          <span className="dinv-status" role="status" data-lf-invite-connect-status={connectState} data-lf-invite-connect-copied={copied === "config" ? "true" : "false"}>
            {connectState === "copied"
              ? tr("已复制完整接入配置（不含明文令牌显示）。粘贴到 DSH 的 MCP 客户端配置并重连即可。", "Complete connection copied (the token is never shown here). Paste it into the DSH MCP client config and reconnect.")
              : connectState === "failed"
                ? tr("无法自动生成接入配置；请使用下方的手动端点与令牌命令。", "Could not build the connection; use the manual endpoint and token command below.")
                : tr("令牌不会显示在页面上；复制后只在你粘贴的地方出现。", "The token is never shown on the page; it appears only where you paste it.")}
          </span>
        </div>
        {connectState === "failed" && (
          <div className="dinv-fallback" role="status" data-lf-invite-connect-fallback="true">
            <p className="dinv-fallback-title">
              {tr("手动接入（回退）", "Manual connection (fallback)")}
              {connectError !== null && <code> {connectError}</code>}
            </p>
            <div className="dinv-field-row">
              <div className="dinv-field">
                <span className="dinv-label">{tr("端点", "Endpoint")}</span>
                <code data-lf-invite-fallback-endpoint="true">{manualEndpoint}</code>
              </div>
              <button type="button" className="dh-btn" data-lf-invite-copy-endpoint="true" onClick={() => void copy("endpoint", manualEndpoint)}>
                {copied === "endpoint" ? tr("已复制", "Copied") : tr("复制", "Copy")}
              </button>
            </div>
            <div className="dinv-field-row">
              <div className="dinv-field">
                <span className="dinv-label">{tr("本机令牌", "Local token")}</span>
                {tokenCommand !== null && tokenCommand !== "" ? (
                  <code data-lf-invite-fallback-command="true">{tokenCommand}</code>
                ) : tokenFile !== null && tokenFile !== "" ? (
                  <code data-lf-invite-fallback-file="true">{tokenFile}</code>
                ) : (
                  <span className="dinv-muted" data-lf-invite-fallback-missing="true">
                    {tr("尚未读取到本机令牌文件；请重试或打开“手动配置 MCP”。", "The local token file could not be read; retry or open “Manual MCP setup”.")}
                  </span>
                )}
              </div>
              {tokenCommand !== null && tokenCommand !== "" && (
                <button type="button" className="dh-btn" data-lf-invite-copy-token-command="true" onClick={() => void copy("command", tokenCommand)}>
                  {copied === "command" ? tr("已复制", "Copied") : tr("复制命令", "Copy command")}
                </button>
              )}
            </div>
            <p className="dinv-note">
              {tr(
                "在终端运行这条命令取得令牌，再把端点与 Bearer 令牌填入 DSH 的 MCP 客户端配置。",
                "Run the command in a terminal to read the token, then put the endpoint and Bearer token into the DSH MCP client config."
              )}
            </p>
          </div>
        )}
      </section>

      {/* ── AI clients (read-only) ────────────────────────────────────────────────────────── */}
      <section className="dinv-card" data-lf-invite-section="clients" aria-labelledby="dinv-clients-title">
        <div className="dinv-card-head">
          <div>
            <h2 id="dinv-clients-title">{tr("AI 客户端", "AI clients")}</h2>
            <p className="dinv-sub">
              {tr(
                "每个客户端使用独立凭证；来源按凭证显示，客户端自报的名称只作补充。",
                "Each client uses its own credential; the source comes from the credential and the self-reported client name is supplementary."
              )}
            </p>
          </div>
          <button type="button" className="dinv-mini" data-lf-invite-clients-refresh="true" onClick={() => setClientsTick((value) => value + 1)}>
            {tr("刷新", "Refresh")}
          </button>
        </div>
        {clientsError && clients === null ? (
          <p className="dinv-note is-warn" role="status" data-lf-invite-clients-error="true">
            {tr("无法读取 AI 客户端列表。", "The AI client list could not be read.")}
          </p>
        ) : clients === null ? (
          <p className="dinv-note" role="status" data-lf-invite-clients-loading="true">
            {tr("读取中…", "Reading…")}
          </p>
        ) : clients.length === 0 ? (
          <p className="dinv-note" data-lf-invite-clients-empty="true">
            {tr("还没有其他 AI 客户端连接过这台机器。", "No other AI client has connected to this machine yet.")}
          </p>
        ) : (
          <ul className="dinv-clients" data-lf-invite-clients="true">
            {clients.map((client) => (
              <li key={client.clientKey} className="dinv-client" data-lf-invite-client={client.clientKey}>
                <span className={"dh-dot is-" + (client.connected ? "ok" : "muted")} aria-hidden="true" />
                <span className="dinv-client-name">{client.label}</span>
                <span className="dinv-client-meta">
                  {client.credentialKind} · {client.profile === "full" ? tr("完整工具", "Full tools") : tr("标准工具", "Standard tools")}
                  {client.connected ? ` · ${tr("已连接", "Connected")}` : ` · ${tr("未连接", "Offline")}`}
                  {client.lastSeenMs !== null ? ` · ${tr("上次活动", "Last seen")} ${formatExpiry(client.lastSeenMs)}` : ""}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>

      {/* ── 2) Invite someone ─────────────────────────────────────────────────────────────── */}
      <section className="dinv-card" data-lf-invite-section="invite" aria-labelledby="dinv-invite-title">
        <div className="dinv-card-head">
          <div>
            <h2 id="dinv-invite-title">{tr("接入别人", "Invite another AI client")}</h2>
            <p className="dinv-sub">
              {tr(
                "生成一个仅本机、标准工具、30 分钟内有效的接入码；来源显示为接入对象。仅私密网络（群组）内的客户端能使用邀请；单机不暴露到公网。",
                "Create an invite that works on this machine only, with standard tools, for 30 minutes; the source shows the invite name. Only clients on your private network (group) can use it; a standalone machine is never exposed publicly."
              )}
            </p>
          </div>
          <span className="dinv-tag">{groupName !== null && groupName !== "" ? `${tr("群组", "Group")} · ${groupName}` : tr("群组", "Group")}</span>
        </div>
        <p className="dinv-note" data-lf-invite-policy-note="true">
          {tr(
            "群组策略变更会撤销所有既有 AI 接入 token（包括已生成的二维码邀请和已连接的 DSH）；变更后请重新生成邀请或重新连接 DSH。",
            "Changing the group policy revokes every existing AI access token (including issued QR invites and connected DSH clients); after a change, mint a new invite or reconnect DSH."
          )}
        </p>
        {!joined ? (
          <p className="dinv-note" data-lf-invite-needs-group="true">
            {tr(
              "加入群组后可用：先在「设置 → 设备与群组」创建或加入群组，再回到这里生成接入码。",
              "Available after joining a group: create or join a group in Settings → Devices & groups, then come back here to mint an invite."
            )}
          </p>
        ) : (
          <>
            <div className="dinv-form">
              <label className="dinv-label" htmlFor="dinv-invite-name">
                {tr("接入对象", "Invite for")}
              </label>
              <input
                id="dinv-invite-name"
                className="dinv-input"
                data-lf-invite-name="true"
                type="text"
                required
                maxLength={80}
                autoComplete="off"
                placeholder={tr("例如：李工的 DSH", "e.g. Li's DSH")}
                value={inviteName}
                onChange={(event) => {
                  setInviteName(event.target.value);
                  if (inviteError !== null) setInviteError(null);
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    void mint();
                  }
                }}
              />
              <span className="dinv-scope" data-lf-invite-scope="true">
                {tr("范围：仅本机（", "Scope: this machine only (")}
                {thisName}
                {tr("） · 标准工具 · 30 分钟内有效 · 可随时撤销", ") · standard tools · valid 30 minutes · revocable")}
              </span>
              <button type="button" className="dh-btn ink" data-lf-invite-mint="true" disabled={minting} onClick={() => void mint()}>
                {minting ? tr("正在生成…", "Creating…") : tr("生成接入邀请", "Create invite")}
              </button>
            </div>
            {inviteError !== null && (
              <p className="dinv-error" role="alert" data-lf-invite-error="true">
                {inviteError}
              </p>
            )}
            {invite !== null && (
              <div className="dinv-invite" data-lf-invite-result="true" data-lf-invite-token-id={invite.tokenId ?? ""}>
                <div className="dinv-invite-top">
                  <div>
                    <span className="dinv-label">{tr("接入码", "Invite code")}</span>
                    <code className="dinv-code" data-lf-invite-code="true">
                      {invite.code}
                    </code>
                  </div>
                  <div className="dinv-invite-actions">
                    <button type="button" className="dh-btn ink" data-lf-invite-copy="true" onClick={() => void copyInvite()}>
                      {inviteCopied ? tr("已复制接入信息", "Invite copied") : tr("复制接入信息", "Copy invite")}
                    </button>
                    <button type="button" className="dh-btn" data-lf-invite-qr-toggle="true" aria-expanded={showQr} onClick={() => setShowQr((open) => !open)}>
                      {showQr ? tr("隐藏二维码", "Hide QR code") : tr("显示二维码", "Show QR code")}
                    </button>
                    {invite.tokenId !== null && (
                      <button
                        type="button"
                        className="dh-btn"
                        data-lf-invite-revoke-current="true"
                        disabled={revoking !== null}
                        onClick={() => void revokeCurrentInvite()}
                      >
                        {revoking === invite.tokenId ? tr("撤销中…", "Revoking…") : tr("撤销邀请", "Revoke invite")}
                      </button>
                    )}
                  </div>
                </div>
                <p className="dinv-invite-meta" data-lf-invite-meta="true">
                  {tr("接入对象：", "For: ")}
                  <b>{invite.name}</b> · {tr("仅本机", "this machine only")} · {tr("标准工具", "standard tools")} ·{" "}
                  {tr(`有效至 ${formatExpiry(invite.expiresAtMs)}（30 分钟内）`, `valid until ${formatExpiry(invite.expiresAtMs)} (30 minutes)`)}
                </p>
                <p className="dinv-note">
                  {tr(
                    "对方把复制的接入信息粘贴到 DSH 的 MCP 客户端配置；来源显示为「",
                    "Paste the copied invite into the DSH MCP client config; the source shows as “"
                  )}
                  {invite.name}
                  {tr("」，客户端自报的名字只作补充。连接后可随时撤销。", "”, and the self-reported client name is supplementary. Revoke it at any time.")}
                </p>
                {showQr && inviteQr !== null && (
                  <div className="dinv-qr" data-lf-invite-qr-box="true">
                    <img data-lf-invite-qr="true" src={inviteQr} alt={tr("接入二维码", "Invite QR code")} width={196} height={196} />
                    <div className="dinv-qr-cap">
                      <b>{tr("二维码 · 可选", "QR code · optional")}</b>
                      <span>
                        {tr(
                          "与「复制接入信息」相同的一份接入信息，供支持扫码的客户端使用；不指向公网页面，没有扫码客户端时复制文本仍然完整可用。",
                          "The same connection as “Copy invite”, for clients that can scan; it points at no public page, and the copied text stays complete without a QR client."
                        )}
                      </span>
                    </div>
                  </div>
                )}
              </div>
            )}
            <div className="dinv-tokens" data-lf-invite-tokens="true">
              <div className="dinv-tokens-head">
                <h3>{tr("这台机器的有效接入", "Active invites for this machine")}</h3>
                <button type="button" className="dinv-mini" data-lf-invite-tokens-refresh="true" onClick={() => setTokensTick((value) => value + 1)}>
                  {tr("刷新", "Refresh")}
                </button>
              </div>
              {tokensError !== null && (
                <p className="dinv-error" role="status" data-lf-invite-tokens-error="true">
                  {tr("无法读取令牌列表：", "The token list could not be read: ")}
                  {tokensError}
                </p>
              )}
              {tokens === null && tokensError === null ? (
                <p className="dinv-note" role="status" data-lf-invite-tokens-loading="true">
                  {tr("读取中…", "Reading…")}
                </p>
              ) : activeTokens.length === 0 ? (
                <p className="dinv-note" data-lf-invite-tokens-empty="true">
                  {tr("这台机器当前没有有效的接入令牌。", "This machine has no active invites right now.")}
                </p>
              ) : (
                <ul className="dinv-token-list" data-lf-invite-token-list="true">
                  {activeTokens.map((token) => (
                    <li key={token.id} className="dinv-token-row" data-lf-invite-token={token.id}>
                      <div className="dinv-token-main">
                        <span className="dinv-token-name" data-lf-invite-token-name="true">
                          {token.name}
                        </span>
                        <span className="dinv-token-meta">
                          {token.deviceIds.length === 1 && token.deviceIds[0] === thisId
                            ? tr("仅本机 · 标准工具", "this machine only · standard tools")
                            : tr(`${token.deviceIds.length} 台机器`, `${token.deviceIds.length} machines`)}
                          {token.expiresMs !== null
                            ? ` · ${tr(`到期 ${formatExpiry(token.expiresMs)}`, `expires ${formatExpiry(token.expiresMs)}`)}`
                            : ` · ${tr("无到期时间", "no expiry")}`}
                        </span>
                      </div>
                      <button
                        type="button"
                        className="dh-btn"
                        data-lf-invite-revoke={token.id}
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
                <p className="dinv-error" role="alert" data-lf-invite-revoke-error="true">
                  {revokeError}
                </p>
              )}
              <p className="dinv-note">
                {tr(
                  "撤销后，使用该令牌的客户端立即失去访问；已连接的客户端会出现在上面的 AI 客户端列表。",
                  "After revoking, a client using that token loses access immediately; connected clients appear in the AI clients list above."
                )}
              </p>
            </div>
          </>
        )}
      </section>

      {/* ── 3) Manual MCP (collapsed) ─────────────────────────────────────────────────────── */}
      <details className="dinv-manual" data-lf-invite-manual="true">
        <summary>{tr("手动配置 MCP（端点与令牌）", "Manual MCP setup (endpoint & token)")}</summary>
        <div className="dinv-manual-body">
          <div className="dinv-field-row">
            <div className="dinv-field">
              <span className="dinv-label">{tr("本机端点", "Local endpoint")}</span>
              <code data-lf-invite-local-endpoint="true">{localEndpoint}</code>
            </div>
            <button type="button" className="dinv-mini" data-lf-invite-copy-local-endpoint="true" onClick={() => void copy("local-endpoint", localEndpoint)}>
              {copied === "local-endpoint" ? tr("已复制", "Copied") : tr("复制", "Copy")}
            </button>
          </div>
          {joined && (
            <div className="dinv-field-row">
              <div className="dinv-field">
                <span className="dinv-label">{tr("群组端点", "Group endpoint")}</span>
                <code data-lf-invite-group-endpoint="true">{groupEndpoint}</code>
              </div>
              <button type="button" className="dinv-mini" data-lf-invite-copy-group-endpoint="true" onClick={() => void copy("group-endpoint", groupEndpoint)}>
                {copied === "group-endpoint" ? tr("已复制", "Copied") : tr("复制", "Copy")}
              </button>
            </div>
          )}
          <div className="dinv-field-row">
            <div className="dinv-field">
              <span className="dinv-label">{tr("本机令牌文件", "Local token file")}</span>
              {tokenFile !== null && tokenFile !== "" ? (
                <code data-lf-invite-token-file="true">{tokenFile}</code>
              ) : (
                <span className="dinv-muted">{tr("尚未读取到", "Not read yet")}</span>
              )}
            </div>
          </div>
          <div className="dinv-field-row">
            <div className="dinv-field">
              <span className="dinv-label">{tr("读取令牌的命令", "Token command")}</span>
              {tokenCommand !== null && tokenCommand !== "" ? (
                <code data-lf-invite-token-command="true">{tokenCommand}</code>
              ) : (
                <span className="dinv-muted">{tr("尚未读取到", "Not read yet")}</span>
              )}
            </div>
            {tokenCommand !== null && tokenCommand !== "" && (
              <button type="button" className="dinv-mini" data-lf-invite-copy-manual-command="true" onClick={() => void copy("manual-command", tokenCommand)}>
                {copied === "manual-command" ? tr("已复制", "Copied") : tr("复制", "Copy")}
              </button>
            )}
          </div>
          <p className="dinv-note">
            {tr(
              "用于无法一键连接、或不在私密网络里的客户端；令牌相当于 AI 的钥匙，只交给信任的客户端，不再使用时请撤销。",
              "For clients that cannot use the one-button copy or are not on your private network. A token is the AI's key — give it only to clients you trust and revoke it when no longer used."
            )}
          </p>
        </div>
      </details>

      {/* ── 4) No approval UI; emergency stop lives outside the page ──────────────────────── */}
      <section className="dinv-card dinv-note-card" data-lf-invite-section="approval" aria-labelledby="dinv-approval-title">
        <h2 id="dinv-approval-title">{tr("关于审批与急停", "About approvals and emergency stop")}</h2>
        <p className="dinv-note" data-lf-invite-approval-note="true">
          {tr(
            "此版本没有逐次审批入口。需要确认的调用会立即失败（approval_unavailable），不会等待，也不会留下待确认项。默认策略是允许 + 工作台外急停 + 审计。要停止 AI，请用桌面托盘的 Stop AI Work（或 scripts/operator-stop stop）；恢复用 Resume AI Work（或 scripts/operator-stop resume）。",
            "This build has no approval card. A call that needs confirmation fails immediately (approval_unavailable): it does not wait and leaves no pending item. The default posture is allow + stop outside the workbench + audit. To stop the AI use the desktop tray Stop AI Work (or scripts/operator-stop stop); to resume use Resume AI Work (or scripts/operator-stop resume)."
          )}
        </p>
      </section>
    </div>
  );
}

export default DInviteAccess;
