/**
 * AI 接入 settings panel (2026-12-28): one button connects an AI.
 *
 * The first level is one action and one result:
 *  - `连接 AI` mints a this-machine, long-lived, operating fleet token when joined (or copies the
 *    local install-token connection when standalone), auto-copies one connection code and shows
 *    the same connection as a QR code;
 *  - `AI 连接` merges `/api/local/clients` with this device's active fleet tokens, names the
 *    client in plain language, and disconnects it: fleet rows revoke the token, the `本机 AI`
 *    install row rotates the local install token (`POST /api/local/install-token/rotate`).
 *
 * The second level (`高级选项`) keeps the deliberate exceptions: a 30-minute core-tools
 * read-only token, the manual endpoint/token facts, and the approval/emergency-stop reference.
 * No client name, scope, lifetime, tool profile, permission or endpoint is asked at the first
 * level. The connection code is the credential: it is copied and drawn as a QR, never rendered as
 * inline token text, and is not persisted by the page.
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
  rotateInstallToken,
  type FetchLike
} from "../localApi";
import type { HostlessToken } from "./localGroupModel";
import { trayResume, trayStop } from "./trayCopy";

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
  /** Whether this computer is a group admin; members cannot mint connection codes. Defaults to admin. */
  isAdmin?: boolean;
  onChanged?: () => void;
};

export type AiConnectionMode = "joined" | "standalone";

export type AiConnection = {
  mode: AiConnectionMode;
  label: string;
  token: string;
  tokenId: string | null;
  clientId: string;
  clientName: string;
  endpoint: string;
  altEndpoint: string | null;
  temporary: boolean;
  expiresAtMs: number | null;
  allowDestructive: boolean;
  localGenerated: boolean;
};

export type AiConnectionRow = {
  key: string;
  kind: "install" | "fleet";
  tokenId: string | null;
  label: string;
  connected: boolean;
  lastSeenMs: number | null;
  waiting: boolean;
  deviceCount: number | null;
  expiresAtMs: number | null;
  expiryKnown: boolean;
  allowDestructive: boolean | null;
  temporary: boolean;
  pending: boolean;
};

const LOCAL_AI_LABEL = "本机 AI";
const LOCAL_CLIENT_ID = "dsh-local";
const LOCAL_CLIENT_NAME = "DeepSeek Harness";
const TEMP_TTL_S = 1800;

/** The local `/mcp/all` gateway on this listener; the same URL is the work.saisi.online tunnel. */
export function localAllEndpoint(localEndpoint: string): string {
  const trimmed = localEndpoint.trim().replace(/\/+$/, "");
  if (trimmed.endsWith("/mcp/all")) return trimmed;
  if (trimmed.endsWith("/mcp")) return `${trimmed}/all`;
  return `${trimmed}/mcp/all`;
}

/** Next free `AI <n>` label; no name input is ever shown. */
export function nextAiLabel(names: readonly string[]): string {
  let max = 0;
  for (const name of names) {
    const match = /^AI (\d+)$/.exec(name.trim());
    if (match !== null) max = Math.max(max, Number(match[1]));
  }
  return `AI ${max + 1}`;
}

/** Stable client id for a minted fleet token (contract charset, at most 64). */
export function clientIdForToken(tokenId: string | null): string {
  const prefix = tokenId !== null ? tokenId.replace(/[^a-zA-Z0-9._-]/g, "").slice(0, 12) : "";
  return `ai-${prefix !== "" ? prefix : "page"}`;
}

/** The compact connection URI used as the QR payload (and as the first line of the copied text). */
export function connectionUri(connection: AiConnection): string {
  const params = new URLSearchParams();
  params.set("endpoint", connection.endpoint);
  if (connection.altEndpoint !== null && connection.altEndpoint !== connection.endpoint) {
    params.set("alt", connection.altEndpoint);
  }
  params.set("token", connection.token);
  params.set("client_id", connection.clientId);
  params.set("client_name", connection.clientName);
  params.set("label", connection.label);
  params.set("permission", connection.allowDestructive ? "operate" : "view");
  params.set("scope", "this_machine");
  if (connection.expiresAtMs !== null) params.set("expires_at_ms", String(connection.expiresAtMs));
  return `summrise://connect?${params.toString()}`;
}

/** The copied connection code: the URI followed by the same facts in plain language for an AI. */
export function connectionText(connection: AiConnection): string {
  const lines = [
    connectionUri(connection),
    "",
    "Summrise connection code / Summrise 连接码",
    "Send this to the AI and ask it to configure a Summrise MCP client with these values.",
    "把这段发给 AI，让它按下面的地址、令牌和标识配置 Summrise MCP 客户端：",
    `endpoint / 地址: ${connection.endpoint}`
  ];
  if (connection.altEndpoint !== null && connection.altEndpoint !== connection.endpoint) {
    lines.push(`alt endpoint / 备用地址: ${connection.altEndpoint}`);
  }
  lines.push(
    `token / 令牌: ${connection.token}`,
    `client id / 客户端 ID: ${connection.clientId}`,
    `client name / 客户端名称: ${connection.clientName}`,
    `permission / 权限: ${
      connection.allowDestructive
        ? "may view and operate this computer / 可以查看和操作这台电脑"
        : "view only / 只能查看，不能操作"
    }`,
    `expiry / 期限: ${
      connection.expiresAtMs !== null
        ? "30 minutes / 30 分钟内有效"
        : "until disconnected / 长期有效，直到你断开"
    }`
  );
  return `${lines.join("\n")}\n`;
}

export function connectionQrPayload(connection: AiConnection): string {
  return connectionUri(connection);
}

export type BuildRowsInput = {
  clients: readonly AccessClient[] | null;
  tokens: readonly HostlessToken[] | null;
  thisId: string;
  joined: boolean;
  localGenerated: boolean;
  pending: readonly AiConnection[];
  nowMs: number;
};

/**
 * Merge verified client rows with active fleet tokens into the one `AI 连接` list.
 *
 * Fleet tokens are the page-created connections: they appear while active even before the AI has
 * called. The install credential is the device credential; it appears only when a local client is
 * connected or this page generated a local code, never as an unexplained permanent first row.
 * A fresh connection is added as a pending row while the reads are still catching up.
 */
export function buildAiRows(input: BuildRowsInput): AiConnectionRow[] {
  const { clients, tokens, thisId, joined, localGenerated, pending, nowMs } = input;
  const tokenById = new Map<string, HostlessToken>();
  if (joined && tokens !== null) {
    for (const token of tokens) {
      if (token.revoked) continue;
      if (!token.deviceIds.includes(thisId)) continue;
      if (token.expiresMs !== null && token.expiresMs <= nowMs) continue;
      tokenById.set(token.id, token);
    }
  }

  let installClient: AccessClient | null = null;
  const fleetClients = new Map<string, AccessClient>();
  for (const client of clients ?? []) {
    if (client.credentialKind === "install_token" || client.clientKey === "install") {
      installClient = client;
    } else if (joined && client.credentialKind === "fleet_token" && client.credentialId !== "") {
      fleetClients.set(client.credentialId, client);
    }
  }

  const rows: AiConnectionRow[] = [];
  const seenTokenIds = new Set<string>();
  for (const token of tokenById.values()) {
    seenTokenIds.add(token.id);
    const client = fleetClients.get(token.id);
    const label = client !== undefined && client.label !== "" ? client.label : token.name;
    const connected = client?.connected === true;
    const lastSeenMs = client?.lastSeenMs ?? null;
    rows.push({
      key: `token:${token.id}`,
      kind: "fleet",
      tokenId: token.id,
      label,
      connected,
      lastSeenMs,
      waiting: !connected && lastSeenMs === null,
      deviceCount: token.deviceIds.length,
      expiresAtMs: token.expiresMs,
      expiryKnown: true,
      allowDestructive: token.allowDestructive,
      temporary: token.expiresMs !== null,
      pending: false
    });
  }
  for (const client of fleetClients.values()) {
    if (seenTokenIds.has(client.credentialId)) continue;
    rows.push({
      key: `token:${client.credentialId}`,
      kind: "fleet",
      tokenId: client.credentialId,
      label: client.label,
      connected: client.connected,
      lastSeenMs: client.lastSeenMs,
      waiting: !client.connected && client.lastSeenMs === null,
      deviceCount: null,
      expiresAtMs: null,
      expiryKnown: false,
      allowDestructive: null,
      temporary: false,
      pending: false
    });
  }

  if (installClient !== null || localGenerated) {
    if (installClient !== null && !installClient.connected && !localGenerated) {
      // A stale install observation without an active local code is not a connection.
    } else {
      const connected = installClient?.connected === true;
      const lastSeenMs = installClient?.lastSeenMs ?? null;
      rows.push({
        key: "install",
        kind: "install",
        tokenId: null,
        label: LOCAL_AI_LABEL,
        connected,
        lastSeenMs,
        waiting: !connected && (localGenerated || lastSeenMs === null),
        deviceCount: 1,
        expiresAtMs: null,
        expiryKnown: true,
        allowDestructive: true,
        temporary: false,
        pending: false
      });
    }
  }

  for (const connection of pending) {
    if (connection.mode !== "joined") continue;
    if (connection.tokenId !== null && rows.some((row) => row.tokenId === connection.tokenId)) continue;
    const alreadyPending = rows.some((row) => row.key === `pending:${connection.tokenId ?? connection.label}`);
    if (alreadyPending) continue;
    rows.push({
      key: `pending:${connection.tokenId ?? connection.label}`,
      kind: "fleet",
      tokenId: connection.tokenId,
      label: connection.label,
      connected: false,
      lastSeenMs: null,
      waiting: true,
      deviceCount: 1,
      expiresAtMs: connection.expiresAtMs,
      expiryKnown: true,
      allowDestructive: connection.allowDestructive,
      temporary: connection.temporary,
      pending: true
    });
  }

  return rows.sort((left, right) => {
    const rank = (row: AiConnectionRow) => (row.connected ? 0 : row.waiting ? 1 : 2);
    const order = rank(left) - rank(right);
    if (order !== 0) return order;
    if (left.pending !== right.pending) return left.pending ? -1 : 1;
    if (left.lastSeenMs !== right.lastSeenMs) {
      return (right.lastSeenMs ?? -1) - (left.lastSeenMs ?? -1);
    }
    return left.label.localeCompare(right.label);
  });
}

function parseMintedToken(value: unknown): { token: string; tokenId: string | null; expiresMs: number | null } | null {
  if (typeof value !== "object" || value === null) return null;
  const body = value as Record<string, unknown>;
  const token = typeof body.token === "string" ? body.token.trim() : "";
  if (token === "") return null;
  const record =
    typeof body.token_record === "object" && body.token_record !== null
      ? (body.token_record as Record<string, unknown>)
      : {};
  const rawId =
    typeof record.id === "string"
      ? record.id
      : typeof body.token_id === "string"
        ? body.token_id
        : "";
  const expiresMs = typeof record.expires_ms === "number" && Number.isFinite(record.expires_ms) ? record.expires_ms : null;
  return { token, tokenId: rawId !== "" ? rawId : null, expiresMs };
}

function formatClock(ms: number): string {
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
  const {
    fetchFn,
    joined,
    groupEndpoint,
    localEndpoint,
    tokenFile,
    tokenCommand,
    thisId,
    isAdmin = true,
    onChanged
  } = props;
  const fallbackFetch = useCallback((input: string, init?: RequestInit) => fetch(input, init), []);
  const callFetch = fetchFn ?? fallbackFetch;
  const alive = useRef(true);
  useEffect(
    () => () => {
      alive.current = false;
    },
    []
  );

  // ── the one primary action ──────────────────────────────────────────────────────────────────
  const [connecting, setConnecting] = useState(false);
  const [connection, setConnection] = useState<AiConnection | null>(null);
  const [copyState, setCopyState] = useState<"idle" | "copied" | "ready" | "failed">("idle");
  const [connectError, setConnectError] = useState<string | null>(null);
  const [localGenerated, setLocalGenerated] = useState(false);

  // ── the merged list ────────────────────────────────────────────────────────────────────────
  const [clients, setClients] = useState<AccessClient[] | null>(null);
  const [clientsError, setClientsError] = useState<string | null>(null);
  const [tokens, setTokens] = useState<HostlessToken[] | null>(null);
  const [refreshTick, setRefreshTick] = useState(0);
  const [confirming, setConfirming] = useState<AiConnectionRow | null>(null);
  const [revokingKey, setRevokingKey] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  // ── advanced exceptions ───────────────────────────────────────────────────────────────────
  const [tempBusy, setTempBusy] = useState(false);
  const [tempConnection, setTempConnection] = useState<AiConnection | null>(null);
  const [tempCopyState, setTempCopyState] = useState<"idle" | "copied" | "ready" | "failed">("idle");
  const [tempError, setTempError] = useState<string | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  const refresh = useCallback(() => setRefreshTick((value) => value + 1), []);

  useEffect(() => {
    let live = true;
    void readAccessClients(callFetch).then((result) => {
      if (!live) return;
      if (result.kind === "ok") {
        setClients(result.value.clients);
        setClientsError(null);
      } else {
        setClientsError(
          result.kind === "failed"
            ? result.reason || `HTTP ${result.status}`
            : tr("这个版本读不到连接列表。", "This build cannot read the connection list.")
        );
      }
    });
    return () => {
      live = false;
    };
  }, [callFetch, refreshTick, tr]);

  useEffect(() => {
    if (!joined) {
      setTokens(null);
      return;
    }
    let live = true;
    void readHostlessTokens(callFetch).then((result) => {
      if (!live) return;
      setTokens(result.kind === "ok" ? result.value.tokens : null);
    });
    return () => {
      live = false;
    };
  }, [callFetch, joined, refreshTick, thisId]);

  // No polling: when the operator comes back to this tab, catch up on the connection list.
  useEffect(() => {
    const onVisible = () => {
      if (document.visibilityState !== "hidden") refresh();
    };
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [refresh]);

  useEffect(() => {
    setConnection(null);
    setTempConnection(null);
    setCopyState("idle");
    setTempCopyState("idle");
    setConnectError(null);
    setTempError(null);
    setLocalGenerated(false);
    setConfirming(null);
    setActionError(null);
  }, [joined, thisId]);

  const namesNow = useMemo(() => {
    const names: string[] = [];
    for (const client of clients ?? []) names.push(client.label);
    for (const token of tokens ?? []) names.push(token.name);
    if (connection !== null) names.push(connection.label);
    if (tempConnection !== null) names.push(tempConnection.label);
    return names;
  }, [clients, tokens, connection, tempConnection]);

  const rows = useMemo(
    () =>
      buildAiRows({
        clients,
        tokens,
        thisId,
        joined,
        localGenerated,
        pending: [connection, tempConnection].filter((item): item is AiConnection => item !== null),
        nowMs: Date.now()
      }),
    [clients, tokens, thisId, joined, localGenerated, connection, tempConnection]
  );

  const clientListLoading = clients === null && clientsError === null;
  const listUnavailable = clientsError !== null && rows.length === 0;

  const connectionPermission = (item: AiConnection): string =>
    item.allowDestructive
      ? tr("AI 可以查看和操作这台电脑，直到你断开。", "The AI may view and operate this computer until you disconnect.")
      : tr("AI 只能查看，不能操作；30 分钟内有效。", "The AI may only view, not operate; valid for 30 minutes.");

  const tempPermission = (item: AiConnection): string =>
    item.allowDestructive
      ? tr("AI 可以查看和操作这台电脑，直到你断开。", "The AI may view and operate this computer until you disconnect.")
      : tr("只读连接，30 分钟内有效。", "Read-only connection, valid for 30 minutes.");

  const finishMain = async (next: AiConnection, code: string) => {
    if (!alive.current) return;
    setConnection(next);
    setConnectError(null);
    let copied = false;
    try {
      copied = await copyText(code);
    } catch {
      copied = false;
    }
    if (!alive.current) return;
    setConnecting(false);
    setCopyState(copied ? "copied" : "ready");
    refresh();
    onChanged?.();
  };

  const finishTemp = async (next: AiConnection, code: string) => {
    if (!alive.current) return;
    setTempConnection(next);
    setTempError(null);
    let copied = false;
    try {
      copied = await copyText(code);
    } catch {
      copied = false;
    }
    if (!alive.current) return;
    setTempBusy(false);
    setTempCopyState(copied ? "copied" : "ready");
    refresh();
    onChanged?.();
  };

  const mintMessage = (result: { kind: string; code?: string | null; reason?: string }): string => {
    if (result.kind === "failed" && result.code === "admin_required") {
      return tr(
        "这台电脑不是群组管理员，暂时不能生成连接码。请让管理员在管理员电脑上生成，或打开下方「高级选项」手动配置。",
        "This computer is not a group admin, so it cannot create a connection code. Ask an admin to create it on an admin computer, or open Advanced below for manual setup."
      );
    }
    const reason = result.kind === "failed" && typeof result.reason === "string" ? result.reason : "";
    return tr(
      `无法生成连接码${reason !== "" ? `：${reason}` : ""}。请重试；如果仍失败，打开下方「高级选项」。`,
      `Could not create the connection code${reason !== "" ? `: ${reason}` : ""}. Retry; if it still fails, open Advanced below.`
    );
  };

  const connectDefault = async () => {
    if (connecting) return;
    setConnecting(true);
    setConnectError(null);
    if (joined) {
      const label = nextAiLabel(namesNow);
      const result = await mintFleetToken({ name: label, deviceIds: [thisId], allowDestructive: true }, callFetch);
      if (!alive.current) return;
      if (result.kind !== "ok") {
        setConnecting(false);
        setConnectError(mintMessage(result));
        return;
      }
      const minted = parseMintedToken(result.value);
      if (minted === null) {
        setConnecting(false);
        setConnectError(
          tr("服务器没有返回连接信息。请重试；如果仍失败，打开下方「高级选项」。", "The server returned no connection. Retry; if it still fails, open Advanced below.")
        );
        return;
      }
      const endpoint = localAllEndpoint(localEndpoint);
      const alt = groupEndpoint.trim();
      const next: AiConnection = {
        mode: "joined",
        label,
        token: minted.token,
        tokenId: minted.tokenId,
        clientId: clientIdForToken(minted.tokenId),
        clientName: label,
        endpoint,
        altEndpoint: alt !== "" && alt !== endpoint ? alt : null,
        temporary: false,
        expiresAtMs: null,
        allowDestructive: true,
        localGenerated: false
      };
      await finishMain(next, connectionText(next));
      return;
    }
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
      const endpoint = typeof record.endpoint === "string" ? record.endpoint : "";
      const token = typeof record.token === "string" ? record.token : "";
      if (!response.ok || endpoint === "" || token === "") {
        const code = typeof record.error === "string" ? record.error : `http_${response.status}`;
        if (!alive.current) return;
        setConnecting(false);
        setConnectError(
          code === "install_token_unavailable"
            ? tr(
                "这台电脑还没有可用的本机凭证；请打开下方「高级选项 → 手动配置 MCP」，或重启设备后再试。",
                "This computer has no usable local credential yet; open Advanced → Manual MCP setup below, or restart the device and retry."
              )
            : tr(`无法生成连接码（${code}）。请重试，或打开下方「高级选项」。`, `Could not create the connection code (${code}). Retry, or open Advanced below.`)
        );
        return;
      }
      const localEndpointValue = typeof record.endpoint === "string" && record.endpoint !== "" ? record.endpoint : localEndpoint;
      const next: AiConnection = {
        mode: "standalone",
        label: LOCAL_AI_LABEL,
        token,
        tokenId: null,
        clientId: LOCAL_CLIENT_ID,
        clientName: LOCAL_CLIENT_NAME,
        endpoint: localEndpointValue,
        altEndpoint: null,
        temporary: false,
        expiresAtMs: null,
        allowDestructive: true,
        localGenerated: true
      };
      setLocalGenerated(true);
      await finishMain(next, connectionText(next));
    } catch (cause) {
      if (!alive.current) return;
      setConnecting(false);
      setConnectError(
        tr(
          `无法生成连接码：${errorSentence(cause) || "网络错误"}。请重试，或打开下方「高级选项」。`,
          `Could not create the connection code: ${errorSentence(cause) || "network error"}. Retry, or open Advanced below.`
        )
      );
    }
  };

  const copyCurrent = async () => {
    if (connection === null) return;
    let copied = false;
    try {
      copied = await copyText(connectionText(connection));
    } catch {
      copied = false;
    }
    if (!alive.current) return;
    setCopyState(copied ? "copied" : "failed");
  };

  const connectTemporary = async () => {
    if (!joined || tempBusy) return;
    setTempBusy(true);
    setTempError(null);
    const label = nextAiLabel(namesNow);
    const result = await mintFleetToken(
      {
        name: label,
        deviceIds: [thisId],
        tools: [...PINNED_PROFILES.core],
        allowDestructive: false,
        expiresInS: TEMP_TTL_S
      },
      callFetch
    );
    if (!alive.current) return;
    if (result.kind !== "ok") {
      setTempBusy(false);
      setTempError(mintMessage(result));
      return;
    }
    const minted = parseMintedToken(result.value);
    if (minted === null) {
      setTempBusy(false);
      setTempError(tr("服务器没有返回临时连接信息。请重试。", "The server returned no temporary connection. Retry."));
      return;
    }
    const endpoint = localAllEndpoint(localEndpoint);
    const alt = groupEndpoint.trim();
    const expiresAtMs =
      minted.expiresMs !== null ? minted.expiresMs : Date.now() + TEMP_TTL_S * 1000;
    const next: AiConnection = {
      mode: "joined",
      label,
      token: minted.token,
      tokenId: minted.tokenId,
      clientId: clientIdForToken(minted.tokenId),
      clientName: label,
      endpoint,
      altEndpoint: alt !== "" && alt !== endpoint ? alt : null,
      temporary: true,
      expiresAtMs,
      allowDestructive: false,
      localGenerated: false
    };
    await finishTemp(next, connectionText(next));
  };

  const copyTemporary = async () => {
    if (tempConnection === null) return;
    let copied = false;
    try {
      copied = await copyText(connectionText(tempConnection));
    } catch {
      copied = false;
    }
    if (!alive.current) return;
    setTempCopyState(copied ? "copied" : "failed");
  };

  const copyManual = async (key: string, text: string) => {
    if (text === "") return;
    try {
      if (await copyText(text)) setCopiedKey(key);
    } catch {
      setCopiedKey(null);
    }
  };

  const beginDisconnect = (row: AiConnectionRow) => {
    setActionError(null);
    setConfirming(row);
  };

  const cancelDisconnect = () => {
    if (revokingKey !== null) return;
    setConfirming(null);
    setActionError(null);
  };

  const disconnectActionText = (row: AiConnectionRow): string => {
    if (row.kind === "install") {
      return tr(
        "“本机 AI”使用这台电脑的本机凭证。断开后，所有用本机凭证连接的 AI 都需要重新连接。确定断开？",
        "“本机 AI” uses this computer's local credential. Disconnecting forces every local-credential AI to reconnect. Disconnect?"
      );
    }
    if (row.deviceCount !== null && row.deviceCount > 1) {
      return tr(
        `断开后，${row.deviceCount} 台电脑上的这个 AI 都会失去访问。确定断开？`,
        `This AI will lose access on all ${row.deviceCount} computers. Disconnect?`
      );
    }
    return tr("断开后，这个 AI 不能再访问这台电脑。确定断开？", "This AI will no longer access this computer. Disconnect?");
  };

  const confirmDisconnect = async () => {
    if (confirming === null || revokingKey !== null) return;
    const row = confirming;
    setRevokingKey(row.key);
    setActionError(null);
    let result: Awaited<ReturnType<typeof revokeFleetToken>>;
    if (row.kind === "install") {
      result = await rotateInstallToken(callFetch);
    } else if (row.tokenId !== null) {
      result = await revokeFleetToken(row.tokenId, callFetch);
    } else {
      result = {
        kind: "failed",
        status: 0,
        reason: tr("这条连接没有可撤销的凭证。", "This connection has no revocable credential."),
        code: "missing_token_id",
        retryAfterMs: null
      };
    }
    if (!alive.current) return;
    setRevokingKey(null);
    if (result.kind !== "ok") {
      const reason = result.kind === "failed" ? result.reason : result.code === "admin_required" ? "" : "";
      const code = result.kind === "failed" ? result.code : result.kind === "unavailable" ? result.code : null;
      setActionError(
        code === "admin_required"
          ? tr("需要群组管理员才能断开这个连接。请让管理员在管理员电脑上操作。", "A group admin is needed to disconnect this connection. Ask an admin to do it on an admin computer.")
          : tr(`断开失败${reason !== "" ? `：${reason}` : ""}。请重试。`, `Could not disconnect${reason !== "" ? `: ${reason}` : ""}. Retry.`)
      );
      return;
    }
    setConfirming(null);
    if (row.kind === "install") {
      setLocalGenerated(false);
      if (connection !== null && connection.mode === "standalone") {
        setConnection(null);
        setCopyState("idle");
      }
    } else if (row.tokenId !== null) {
      if (connection !== null && connection.tokenId === row.tokenId) {
        setConnection(null);
        setCopyState("idle");
      }
      if (tempConnection !== null && tempConnection.tokenId === row.tokenId) {
        setTempConnection(null);
        setTempCopyState("idle");
      }
    }
    refresh();
    onChanged?.();
  };

  const mainQr = useMemo(() => {
    if (connection === null) return null;
    const svg = encodeQrSvg(connectionQrPayload(connection), {
      moduleSize: 4,
      margin: 3,
      label: tr("连接二维码", "Connection QR code")
    });
    return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
  }, [connection, tr]);

  const tempQr = useMemo(() => {
    if (tempConnection === null) return null;
    const svg = encodeQrSvg(connectionQrPayload(tempConnection), {
      moduleSize: 4,
      margin: 3,
      label: tr("临时连接二维码", "Temporary connection QR code")
    });
    return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
  }, [tempConnection, tr]);

  const mainStatusText = (): string => {
    if (copyState === "copied") return tr("连接码已生成，已自动复制。", "Connection code generated and copied.");
    if (copyState === "failed") return tr("复制被浏览器阻止；请点「复制连接码」重试。", "The browser blocked copying; use “Copy connection code” to retry.");
    return tr("连接码已生成，请复制。", "Connection code generated; copy it now.");
  };

  const tempStatusText = (): string => {
    if (tempCopyState === "copied") return tr("临时连接码已生成，已自动复制。", "Temporary connection code generated and copied.");
    if (tempCopyState === "failed") return tr("复制被浏览器阻止；请点「复制临时连接码」重试。", "The browser blocked copying; use “Copy temporary code” to retry.");
    return tr("临时连接码已生成，请复制。", "Temporary connection code generated; copy it now.");
  };

  const rowStatus = (row: AiConnectionRow): "connected" | "waiting" | "seen" => {
    if (row.connected) return "connected";
    if (row.waiting) return "waiting";
    return "seen";
  };

  const rowMeta = (row: AiConnectionRow): string => {
    const parts: string[] = [];
    if (row.deviceCount !== null) {
      parts.push(row.deviceCount > 1 ? tr(`${row.deviceCount} 台电脑`, `${row.deviceCount} computers`) : tr("仅这台电脑", "this computer only"));
    }
    if (row.expiryKnown) {
      parts.push(
        row.expiresAtMs !== null
          ? tr("30 分钟内有效", "valid 30 minutes")
          : tr("长期有效", "long-lived")
      );
    }
    if (row.allowDestructive !== null) {
      parts.push(row.allowDestructive ? tr("可操作", "may operate") : tr("只读", "view only"));
    }
    if (row.lastSeenMs !== null && !row.connected && !row.waiting) {
      parts.push(tr(`最近使用 ${formatClock(row.lastSeenMs)}`, `last used ${formatClock(row.lastSeenMs)}`));
    }
    return parts.join(" · ");
  };

  const rowStatusText = (row: AiConnectionRow): string => {
    const status = rowStatus(row);
    if (status === "connected") return tr("已连接", "Connected");
    if (status === "waiting") return tr("等待连接", "Waiting");
    return "";
  };

  return (
    <div className="dinv dconn" data-lf-invite-access="true" data-lf-invite-joined={joined ? "true" : "false"} data-lf-ai-access="true">
      {/* ── the one action ─────────────────────────────────────────────────────────────────── */}
      <section className="dinv-card dconn-main" data-lf-ai-main="true" aria-labelledby="dconn-title">
        <div className="dinv-card-head">
          <div>
            <h2 id="dconn-title">{tr("连接 AI", "Connect AI")}</h2>
            <p className="dinv-sub">
              {tr(
                "点一下，生成连接码。把它发给 AI，AI 就能查看和操作这台电脑，直到你断开。",
                "One click generates a connection code. Send it to an AI and it can view and operate this computer until you disconnect."
              )}
            </p>
          </div>
        </div>

        {joined && !isAdmin && (
          <p className="dinv-note" role="status" data-lf-ai-member-note="true">
            {tr(
              "这台电脑不是群组管理员：连接码需由管理员在管理员电脑上生成。你仍可查看已有连接，或打开下方「高级选项」手动配置。",
              "This computer is not a group admin: a connection code must be created by an admin on their computer. You can still view existing connections, or open Advanced below for manual setup."
            )}
          </p>
        )}

        {connection === null ? (
          <div className="dinv-connect-row dconn-connect-row">
            <button
              type="button"
              className="dh-btn ink dconn-primary"
              data-lf-ai-connect="true"
              disabled={connecting}
              onClick={() => void connectDefault()}
            >
              {connecting ? tr("正在生成…", "Preparing…") : tr("连接 AI", "Connect AI")}
            </button>
            <span className="dinv-muted">
              {tr("不需要填写任何内容。", "Nothing to fill in.")}
            </span>
          </div>
        ) : (
          <div className="dconn-result" data-lf-ai-connect-result="true" data-lf-ai-connect-temporary={connection.temporary ? "true" : "false"}>
            <div className="dconn-result-grid">
              <div className="dconn-qr-wrap">
                {mainQr !== null && (
                  <img data-lf-ai-connect-qr="true" src={mainQr} alt={tr("连接二维码", "Connection QR code")} width={220} height={220} />
                )}
                <span className="dconn-qr-cap">{tr("二维码和文本是同一个连接", "QR and text are the same connection")}</span>
              </div>
              <div className="dconn-result-body">
                <p className="dconn-result-state" role="status" data-lf-ai-connect-status={copyState}>
                  {mainStatusText()}
                </p>
                <div className="dconn-result-actions">
                  <button type="button" className="dh-btn ink" data-lf-ai-connect-copy="true" onClick={() => void copyCurrent()}>
                    {copyState === "copied" ? tr("已复制连接码", "Code copied") : tr("复制连接码", "Copy connection code")}
                  </button>
                  {connection.mode === "joined" && (
                    <button
                      type="button"
                      className="dh-btn"
                      data-lf-ai-connect-another="true"
                      disabled={connecting}
                      onClick={() => void connectDefault()}
                    >
                      {connecting ? tr("正在生成…", "Preparing…") : tr("连接另一个 AI", "Connect another AI")}
                    </button>
                  )}
                </div>
                <p className="dconn-result-prompt">{tr("把连接码发给 AI（复制后粘贴到你的客户端）。二维码和上面的文本是同一个连接。", "Send the code to the AI (copy it and paste it into your client). The QR code and the text above are the same connection.")}</p>
                <p className="dinv-note dconn-permission">{connectionPermission(connection)}</p>
                <p className="dconn-tiny">{tr("连接码只显示这一次，请现在发给 AI。", "The code is shown only this time; send it to the AI now.")}</p>
              </div>
            </div>
          </div>
        )}

        {connectError !== null && (
          <p className="dinv-error" role="alert" data-lf-ai-connect-error="true">
            {connectError}
          </p>
        )}
      </section>

      {/* ── one list, one disconnect --------------------------------------------------------- */}
      <section className="dinv-card dconn-list" data-lf-ai-list="true" aria-labelledby="dconn-list-title">
        <div className="dinv-card-head">
          <div>
            <h2 id="dconn-list-title">{tr("AI 连接", "AI connections")}</h2>
            <p className="dinv-sub">
              {tr(
                "可以连接这台电脑的 AI。等待连接表示连接码已生成、客户端还没有连上；不使用时点「断开」。",
                "AIs that can connect to this computer. Waiting means the code was generated and the client has not connected yet; use Disconnect when you are done."
              )}
            </p>
          </div>
        </div>
        <p className="dinv-note dconn-list-note" data-lf-ai-list-note="true">
          {tr(
            "「本机 AI」是这台电脑自带的凭证；AI 1、AI 2 是点「连接 AI」后新生成的、仅限这台电脑的连接。",
            "The built-in AI row is this computer's own credential; AI 1, AI 2 are connections created by Connect AI for this computer only."
          )}
        </p>

        {listUnavailable ? (
          <p className="dinv-error dconn-list-error" role="status" data-lf-ai-list-error="true">
            {tr("连接列表暂时读不到。", "The connection list could not be read.")}
            <button type="button" className="dh-btn dconn-retry" data-lf-ai-list-retry="true" onClick={refresh}>
              {tr("重试", "Retry")}
            </button>
          </p>
        ) : clientListLoading && rows.length === 0 ? (
          <p className="dinv-note" role="status" data-lf-ai-list-loading="true">
            {tr("读取中…", "Reading…")}
          </p>
        ) : rows.length === 0 ? (
          <p className="dinv-note" data-lf-ai-list-empty="true">
            {tr("还没有 AI 连接。点上面的「连接 AI」开始。", "No AI is connected yet. Use Connect AI above to start.")}
          </p>
        ) : (
          <ul className="dinv-clients dconn-rows" data-lf-ai-clients="true">
            {rows.map((row) => {
              const status = rowStatus(row);
              const isConfirming = confirming !== null && confirming.key === row.key;
              const busy = revokingKey === row.key;
              return (
                <li key={row.key} className="dinv-client dconn-row" data-lf-ai-client={row.key} data-lf-ai-client-kind={row.kind} data-lf-ai-client-status={status} data-lf-ai-client-pending={row.pending ? "true" : "false"}>
                  <div className="dconn-row-main">
                    <div className="dconn-row-title">
                      <span className={"dh-dot is-" + (row.connected ? "ok" : "muted")} aria-hidden="true" />
                      <span className="dinv-client-name" data-lf-ai-client-name="true">{row.label}</span>
                      {rowStatusText(row) !== "" && (
                        <span className={"dconn-status is-" + status} data-lf-ai-client-status-label="true">{rowStatusText(row)}</span>
                      )}
                    </div>
                    <span className="dinv-client-meta" data-lf-ai-client-meta="true">{rowMeta(row)}</span>
                  </div>
                  {isConfirming ? (
                    <div className="dconn-confirm" role="group" aria-label={tr("确认断开", "Confirm disconnect")} data-lf-ai-confirm="true">
                      <span className="dconn-confirm-text">{disconnectActionText(row)}</span>
                      <div className="dconn-confirm-actions">
                        <button type="button" className="dh-btn" data-lf-ai-confirm-cancel="true" disabled={revokingKey !== null} onClick={cancelDisconnect}>
                          {tr("取消", "Cancel")}
                        </button>
                        <button type="button" className="dh-btn dconn-danger" data-lf-ai-confirm-disconnect="true" disabled={revokingKey !== null} onClick={() => void confirmDisconnect()}>
                          {busy ? tr("断开中…", "Disconnecting…") : tr("断开", "Disconnect")}
                        </button>
                      </div>
                    </div>
                  ) : (
                    <button
                      type="button"
                      className="dh-btn dconn-disconnect"
                      data-lf-ai-client-disconnect="true"
                      disabled={revokingKey !== null}
                      onClick={() => beginDisconnect(row)}
                    >
                      {tr("断开", "Disconnect")}
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
        )}

        {actionError !== null && (
          <p className="dinv-error" role="alert" data-lf-ai-action-error="true">
            {actionError}
          </p>
        )}
      </section>

      {/* ── advanced exceptions and reference ------------------------------------------------ */}
      <details className="dinv-manual dconn-advanced" data-lf-ai-advanced="true">
        <summary>{tr("高级选项", "Advanced")}</summary>
        <div className="dinv-manual-body">
          <section className="dconn-section" data-lf-ai-advanced-temp="true">
            <h3>{tr("临时只读连接", "Temporary read-only connection")}</h3>
            {!joined ? (
              <p className="dinv-note">{tr("加入群组后可用。", "Available after joining a group.")}</p>
            ) : (
              <>
                <p className="dinv-note">
                  {tr(
                    "生成一个仅这台电脑、只读、30 分钟内有效的连接码；不需要填写名字。",
                    "Create a connection code for this computer only, read-only, valid for 30 minutes; no name is needed."
                  )}
                </p>
                <div className="dconn-result-actions">
                  <button type="button" className="dh-btn" data-lf-ai-temp-mint="true" disabled={tempBusy} onClick={() => void connectTemporary()}>
                    {tempBusy ? tr("正在生成…", "Preparing…") : tr("生成临时只读连接（30 分钟）", "Create temporary read-only code (30 minutes)")}
                  </button>
                </div>
                {tempError !== null && (
                  <p className="dinv-error" role="alert" data-lf-ai-temp-error="true">
                    {tempError}
                  </p>
                )}
                {tempConnection !== null && (
                  <div className="dconn-temp-result" data-lf-ai-temp-result="true">
                    <p className="dconn-result-state" role="status" data-lf-ai-temp-status={tempCopyState}>
                      {tempStatusText()}
                    </p>
                    <div className="dconn-result-grid">
                      <div className="dconn-qr-wrap">
                        {tempQr !== null && (
                          <img data-lf-ai-temp-qr="true" src={tempQr} alt={tr("临时连接二维码", "Temporary connection QR code")} width={168} height={168} />
                        )}
                        <span className="dconn-qr-cap">{tr("30 分钟内有效", "Valid for 30 minutes")}</span>
                      </div>
                      <div className="dconn-result-body">
                        <div className="dconn-result-actions">
                          <button type="button" className="dh-btn" data-lf-ai-temp-copy="true" onClick={() => void copyTemporary()}>
                            {tempCopyState === "copied" ? tr("已复制临时连接码", "Temporary code copied") : tr("复制临时连接码", "Copy temporary code")}
                          </button>
                        </div>
                        <p className="dconn-result-prompt">{tr("把临时连接码发给 AI（复制后粘贴到你的客户端）。二维码和上面的文本是同一个连接。", "Send the temporary code to the AI (copy it and paste it into your client). The QR code and the text above are the same connection.")}</p>
                        <p className="dinv-note">{tempPermission(tempConnection)}</p>
                      </div>
                    </div>
                  </div>
                )}
              </>
            )}
          </section>

          <section className="dconn-section" data-lf-ai-manual="true">
            <h3>{tr("手动配置 MCP（地址与凭证）", "Manual MCP setup (address & credential)")}</h3>
            <div className="dinv-field-row">
              <div className="dinv-field">
                <span className="dinv-label">{tr("本机端点", "Local endpoint")}</span>
                <code data-lf-ai-local-endpoint="true">{localEndpoint}</code>
              </div>
              <button type="button" className="dinv-mini" data-lf-ai-copy-local-endpoint="true" onClick={() => void copyManual("local-endpoint", localEndpoint)}>
                {copiedKey === "local-endpoint" ? tr("已复制", "Copied") : tr("复制", "Copy")}
              </button>
            </div>
            {joined && (
              <div className="dinv-field-row">
                <div className="dinv-field">
                  <span className="dinv-label">{tr("群组端点", "Group endpoint")}</span>
                  <code data-lf-ai-group-endpoint="true">{groupEndpoint}</code>
                </div>
                <button type="button" className="dinv-mini" data-lf-ai-copy-group-endpoint="true" onClick={() => void copyManual("group-endpoint", groupEndpoint)}>
                  {copiedKey === "group-endpoint" ? tr("已复制", "Copied") : tr("复制", "Copy")}
                </button>
              </div>
            )}
            <div className="dinv-field-row">
              <div className="dinv-field">
                <span className="dinv-label">{tr("本机令牌文件", "Local token file")}</span>
                {tokenFile !== null && tokenFile !== "" ? (
                  <code data-lf-ai-token-file="true">{tokenFile}</code>
                ) : (
                  <span className="dinv-muted">{tr("尚未读取到", "Not read yet")}</span>
                )}
              </div>
            </div>
            <div className="dinv-field-row">
              <div className="dinv-field">
                <span className="dinv-label">{tr("读取令牌的命令", "Token command")}</span>
                {tokenCommand !== null && tokenCommand !== "" ? (
                  <code data-lf-ai-token-command="true">{tokenCommand}</code>
                ) : (
                  <span className="dinv-muted">{tr("尚未读取到", "Not read yet")}</span>
                )}
              </div>
              {tokenCommand !== null && tokenCommand !== "" && (
                <button type="button" className="dinv-mini" data-lf-ai-copy-token-command="true" onClick={() => void copyManual("token-command", tokenCommand)}>
                  {copiedKey === "token-command" ? tr("已复制", "Copied") : tr("复制", "Copy")}
                </button>
              )}
            </div>
          </section>

          <section className="dconn-section" data-lf-ai-help="true">
            <h3>{tr("审批与急停说明", "Approvals and emergency stop")}</h3>
            <p className="dinv-note" data-lf-ai-approval-note="true">
              {tr(
                `此版本没有逐次审批入口；需要确认的调用不会执行，也不会等待。要停止 AI 工作：${trayStop(tr)}；恢复 AI：${trayResume(tr)}。`,
                `This build has no per-call approval card; a call that needs confirmation does not run and does not wait. To stop AI work: ${trayStop(tr)}; to resume: ${trayResume(tr)}.`
              )}
            </p>
            <p className="dinv-note" data-lf-ai-help-note="true">
              {tr(
                "连接码只显示一次，丢失后先断开对应连接再重新点「连接 AI」。群组策略变更会撤销所有已有连接码，变更后需要重新生成。断开只撤销访问，不会停止正在运行的任务。这里默认生成仅这台电脑的连接；多台电脑共用的连接请在群组里管理。",
                "A connection code is shown once; if it is lost, disconnect that connection and use Connect AI again. A group policy change revokes every existing connection code and requires a new one. Disconnect revokes access; it does not stop a running task. This page creates connections for this computer only; manage multi-computer connections in the group."
              )}
            </p>
          </section>
        </div>
      </details>
    </div>
  );
}

export default DInviteAccess;
