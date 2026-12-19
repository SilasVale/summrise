/**
 * Access, in the Option D Chinese voice for the local page (final contract §5/§9; PRODUCT.md
 * "Access"): four parts plus the pending-approval linkage —
 *
 *   1. 接入端点   `/mcp`, `/mcp/all`, `/api/local/mcp`, `/api/group/mcp` + install token facts;
 *   2. AI 客户端   known credentials from `GET /api/local/clients` (display attribution only),
 *                  per-credential tools profile (`core` default / `full`) and recent activity;
 *   3. 确认策略   the device-local policy from `GET|POST /api/local/approvals/policy` with
 *                  revision CAS, conflict reload, corrupt-fallback note and per-credential
 *                  overrides; AI can never read or edit it;
 *   4. 等待确认   the same pending approvals the AI-ops sidebar reads from `/events`, plus
 *                  recent decisions; only the target machine's local page can decide;
 *   5. 令牌       install token path/command and (admin only) fleet token mint/reveal/revoke and
 *                  token-epoch rotation.
 *
 * Bounded reads only: policy / clients / approvals / tokens are read once when the surface opens
 * and again only on an explicit Retry or conflict reload. Nothing polls. The page sends no token,
 * cookie or credential; the backend route requires the loopback same-origin page gate.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { FetchLike } from "../localApi";
import {
  bumpEpoch,
  mintFleetToken,
  readHostlessTokens,
  revokeFleetToken,
  type HostlessStatus,
  type HostlessToken,
  type HostlessTokens
} from "../localApi";
import {
  getApprovalPolicy,
  listApprovals,
  setApprovalPolicy
} from "./operatorApi";
import type { AiApproval, AiApprovalPolicy, AiBrowserPolicy } from "./localAiModel";
import { copyText, formatMoment } from "./LocalGroupShared";
import { roleWord } from "./localGroupModel";
import {
  PINNED_PROFILES,
  readAccessClients,
  setClientProfile,
  withoutTxn,
  type AccessClient,
  type AccessClientsRead,
  type AccessProfile,
  type AccessResult
} from "./accessApi";

const DEFAULT_ASK_TOOLS = ["terminal.write", "runs.exec", "files.write", "files.mkdir", "host.restart"] as const;

const TOOL_ASK_LABEL: Record<string, string> = {
  "terminal.write": "向 Terminal 写入内容",
  "runs.exec": "执行命令 / 运行任务",
  "files.write": "写入文件",
  "files.mkdir": "新建目录",
  "host.restart": "重启设备服务"
};

const BROWSER_ACTIONS: { value: AiBrowserPolicy; label: string; hint: string }[] = [
  { value: "allow", label: "允许", hint: "浏览器动作默认直接执行（推荐）" },
  { value: "ask", label: "每次确认", hint: "每个浏览器动作都进入等待确认" },
  { value: "inherit", label: "跟随工具默认", hint: "按工具自身的敏感级别决定" }
];

const EXPIRY_OPTIONS: { value: string; label: string }[] = [
  { value: "", label: "永久有效" },
  { value: "86400", label: "1 天" },
  { value: "604800", label: "7 天" },
  { value: "2592000", label: "30 天" }
];

type ClientDraft = { clientKey: string; label: string; credentialKind: string; profile: AccessProfile | null };

type PolicyDraft = { askTools: string[]; browserActions: AiBrowserPolicy };

type PolicyConflict = { revision: number | null; message: string };

export type DAccessProps = {
  joined: boolean;
  groupName: string | null;
  thisId: string | null;
  thisName: string;
  status: HostlessStatus | null;
  localEndpoint: string;
  groupEndpoint: string;
  tokenFile: string | null;
  tokenCommand: string | null;
  /** Pending approvals from the page's event state (the same source as the sidebar count). */
  pendingApprovals: readonly AiApproval[];
  /** Recent decisions from the page's event/read state. */
  historyApprovals: readonly AiApproval[];
  fetchFn: FetchLike;
  onChanged: () => void | Promise<void>;
  onOpenGroupPanel: () => void;
  onOpenRecovery: () => void;
  onOpenActivity: () => void;
};

function askToolsOf(scope: { askTools: string[] | null } | undefined, fallback: readonly string[]): string[] {
  return scope?.askTools !== undefined && scope.askTools !== null ? [...scope.askTools] : [...fallback];
}

function browserOf(scope: { browserActions: AiBrowserPolicy | null } | undefined, fallback: AiBrowserPolicy): AiBrowserPolicy {
  return scope?.browserActions !== undefined && scope.browserActions !== null ? scope.browserActions : fallback;
}

function sameDraft(a: PolicyDraft | null, b: PolicyDraft | null): boolean {
  if (a === null || b === null) return a === b;
  return a.browserActions === b.browserActions && [...a.askTools].sort().join(",") === [...b.askTools].sort().join(",");
}

function approvalStateWord(state: string): string {
  switch (state) {
    case "allowed_once":
      return "已允许一次";
    case "denied":
      return "已拒绝";
    case "expired":
      return "已过期";
    case "cancelled":
      return "已取消";
    case "unavailable":
      return "不可用";
    default:
      return "等待确认";
  }
}

function credentialKindWord(kind: string): string {
  switch (kind) {
    case "install_token":
    case "install":
      return "本机安装令牌";
    case "fleet_token":
      return "舰队令牌";
    case "principal":
      return "便携主体";
    case "grant":
      return "旧版授权";
    default:
      return kind;
  }
}

function clientKeyKind(key: string): string {
  if (key === "install") return "install_token";
  if (key.startsWith("token:")) return "fleet_token";
  if (key.startsWith("principal:")) return "principal";
  if (key === "grant") return "grant";
  return "credential";
}

function errorSentence(code: string | null, reason: string, status: number): string {
  switch (code) {
    case "policy_conflict":
      return "策略已被其他页面修改，本次修改未保存。";
    case "invalid_policy":
      return "策略未通过校验：只读工具不能加入询问列表，或字段超出限制。";
    case "audit_unavailable":
      return "审计日志当前不可写，策略未更改；请检查数据目录后重试。";
    case "rate_limited":
      return "操作过于频繁，请稍后重试。";
    case "not_available":
      return status === 404 ? "本机后端尚未提供该接口。" : "本机后端暂不可用。";
    case "network":
      return "本机后端没有应答，请确认设备仍在运行后重试。";
    default:
      return reason !== "" ? reason : `请求失败（HTTP ${status}）`;
  }
}

function profileTools(profiles: { core: string[]; full: string[] } | null, which: AccessProfile): string[] {
  const source = profiles ?? PINNED_PROFILES;
  return withoutTxn(which === "core" ? source.core : source.full);
}

export function DAccess(props: DAccessProps) {
  const { fetchFn } = props;
  const [tick, setTick] = useState(() => Date.now());
  const alive = useRef(true);

  // ── Bounded reads on open ────────────────────────────────────────────────────────────────
  const [policy, setPolicy] = useState<AiApprovalPolicy | null>(null);
  const [policyLoading, setPolicyLoading] = useState(true);
  const [policyError, setPolicyError] = useState<string | null>(null);
  const [policyNotice, setPolicyNotice] = useState<string | null>(null);
  const [policyConflict, setPolicyConflict] = useState<PolicyConflict | null>(null);
  const [policySaving, setPolicySaving] = useState(false);
  const [policyTick, setPolicyTick] = useState(0);

  const [clientsRead, setClientsRead] = useState<AccessResult<AccessClientsRead> | null>(null);
  const [clientsLoading, setClientsLoading] = useState(true);
  const [clientsTick, setClientsTick] = useState(0);
  const [profileBusy, setProfileBusy] = useState<string | null>(null);
  const [profileError, setProfileError] = useState<string | null>(null);
  const [profileNotice, setProfileNotice] = useState<string | null>(null);

  const [approvalRead, setApprovalRead] = useState<AiApproval[]>([]);

  const [tokens, setTokens] = useState<HostlessTokens | null>(null);
  const [tokensLoading, setTokensLoading] = useState(false);
  const [tokensError, setTokensError] = useState<string | null>(null);
  const [tokensTick, setTokensTick] = useState(0);
  const [tokenNotice, setTokenNotice] = useState<string | null>(null);
  const [tokenError, setTokenError] = useState<string | null>(null);
  const [minting, setMinting] = useState(false);
  const [mintName, setMintName] = useState("");
  const [mintDevices, setMintDevices] = useState<string[]>([]);
  const [mintDestructive, setMintDestructive] = useState(false);
  const [mintExpiry, setMintExpiry] = useState("");
  const [createdToken, setCreatedToken] = useState<{ token: string; name: string; pendingSync: boolean } | null>(null);
  const [revoking, setRevoking] = useState<string | null>(null);
  const [confirmRevoke, setConfirmRevoke] = useState<string | null>(null);
  const [rotating, setRotating] = useState(false);
  const [confirmRotate, setConfirmRotate] = useState(false);
  const [copied, setCopied] = useState<string | null>(null);

  const isAdmin = props.joined && props.status?.role === "admin";

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (props.pendingApprovals.length === 0) return;
    const timer = window.setInterval(() => setTick(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [props.pendingApprovals.length]);

  // 1) Policy: one read on open, again only on Retry / conflict reload.
  useEffect(() => {
    let live = true;
    setPolicyLoading(true);
    setPolicyError(null);
    void getApprovalPolicy(fetchFn).then((result) => {
      if (!live || !alive.current) return;
      setPolicyLoading(false);
      if (result.kind !== "ok") {
        setPolicyError(errorSentence(result.serverCode ?? result.code, result.reason, result.status));
        return;
      }
      setPolicy(result.value);
    });
    return () => {
      live = false;
    };
  }, [fetchFn, policyTick]);

  // 2) Clients: one read on open; a 404 degrades to the credentials named by the policy.
  useEffect(() => {
    let live = true;
    setClientsLoading(true);
    void readAccessClients(fetchFn).then((result) => {
      if (!live || !alive.current) return;
      setClientsLoading(false);
      setClientsRead(result);
    });
    return () => {
      live = false;
    };
  }, [fetchFn, clientsTick]);

  // 3) Pending/history: one bounded approvals read; event state wins for known ids.
  useEffect(() => {
    let live = true;
    void listApprovals(undefined, fetchFn).then((result) => {
      if (!live || !alive.current || result.kind !== "ok") return;
      setApprovalRead([...result.value.pending, ...result.value.recent]);
    });
    return () => {
      live = false;
    };
  }, [fetchFn]);

  // 4) Fleet tokens: admin only; a member issues no token read at all.
  useEffect(() => {
    if (!isAdmin) {
      setTokens(null);
      setTokensError(null);
      return;
    }
    let live = true;
    setTokensLoading(true);
    setTokensError(null);
    void readHostlessTokens(fetchFn).then((result) => {
      if (!live || !alive.current) return;
      setTokensLoading(false);
      if (result.kind === "ok") {
        setTokens(result.value);
        return;
      }
      setTokens(null);
      setTokensError(result.kind === "unavailable" ? "群组状态暂不可用，令牌列表未读取。" : errorSentence(result.code, result.reason, result.status));
    });
    return () => {
      live = false;
    };
  }, [fetchFn, isAdmin, tokensTick]);

  // ── Approved merges ──────────────────────────────────────────────────────────────────────
  const allApprovals = useMemo(() => {
    const map = new Map<string, AiApproval>();
    for (const approval of approvalRead) map.set(approval.approvalId, approval);
    for (const approval of props.pendingApprovals) map.set(approval.approvalId, approval);
    for (const approval of props.historyApprovals) {
      const existing = map.get(approval.approvalId);
      // Event state wins over a read; never downgrade a decided approval back to pending.
      if (existing === undefined || existing.state === "pending" || approval.state !== "pending") map.set(approval.approvalId, approval);
    }
    return [...map.values()];
  }, [approvalRead, props.pendingApprovals, props.historyApprovals]);
  const pending = useMemo(
    () => allApprovals.filter((approval) => approval.state === "pending").sort((a, b) => (a.createdAtMs ?? 0) - (b.createdAtMs ?? 0)),
    [allApprovals]
  );
  const history = useMemo(
    () =>
      allApprovals
        .filter((approval) => approval.state !== "pending")
        .sort((a, b) => (b.decidedAtMs ?? b.createdAtMs ?? 0) - (a.decidedAtMs ?? a.createdAtMs ?? 0))
        .slice(0, 12),
    [allApprovals]
  );
  const pendingCount = props.pendingApprovals.length;

  const clientsResult: AccessClientsRead | null = clientsRead !== null && clientsRead.kind === "ok" ? clientsRead.value : null;
  const clientsUnavailable = clientsRead !== null && clientsRead.kind !== "ok";
  const profiles = clientsResult?.profiles ?? null;

  // Known credentials: the clients answer, else the policy's credential keys plus `install`.
  const knownClients = useMemo<ClientDraft[]>(() => {
    if (clientsResult !== null) {
      return clientsResult.clients.map((client: AccessClient) => ({
        clientKey: client.clientKey,
        label: client.label,
        credentialKind: client.credentialKind,
        profile: client.profile
      }));
    }
    const rows: ClientDraft[] = [];
    const seen = new Set<string>();
    rows.push({ clientKey: "install", label: "本机 AI（/mcp）", credentialKind: "install_token", profile: null });
    seen.add("install");
    if (policy !== null) {
      for (const [key, entry] of Object.entries(policy.clients)) {
        if (seen.has(key)) continue;
        seen.add(key);
        rows.push({ clientKey: key, label: entry.label ?? key, credentialKind: clientKeyKind(key), profile: null });
      }
    }
    return rows;
  }, [clientsResult, policy]);

  const clientRows = clientsResult?.clients ?? [];

  // ── Policy editor ────────────────────────────────────────────────────────────────────────
  const [scope, setScope] = useState<string>("default");
  const [overrideOn, setOverrideOn] = useState(false);
  const [draft, setDraft] = useState<PolicyDraft | null>(null);

  const effectiveDraft = useCallback(
    (targetPolicy: AiApprovalPolicy, targetScope: string, targetOverrideOn: boolean): PolicyDraft => {
      if (targetScope === "default") {
        return { askTools: [...targetPolicy.default.askTools], browserActions: targetPolicy.default.browserActions };
      }
      if (!targetOverrideOn) {
        return { askTools: [...targetPolicy.default.askTools], browserActions: targetPolicy.default.browserActions };
      }
      const entry = targetPolicy.clients[targetScope];
      return {
        askTools: askToolsOf(entry, targetPolicy.default.askTools),
        browserActions: browserOf(entry, targetPolicy.default.browserActions)
      };
    },
    []
  );

  // Keep the draft in step with the loaded policy and the selected scope.
  const draftKey = `${scope}:${overrideOn ? "on" : "off"}:${policy?.revision ?? 0}`;
  const lastDraftKey = useRef<string>("");
  useEffect(() => {
    if (policy === null) {
      setDraft(null);
      lastDraftKey.current = "";
      return;
    }
    if (lastDraftKey.current === draftKey) return;
    lastDraftKey.current = draftKey;
    setDraft(effectiveDraft(policy, scope, overrideOn));
  }, [draftKey, policy, scope, overrideOn, effectiveDraft]);

  useEffect(() => {
    if (scope === "default") {
      setOverrideOn(true);
      return;
    }
    const entry = policy?.clients[scope];
    setOverrideOn(entry !== undefined && (entry.askTools !== null || entry.browserActions !== null));
  }, [scope, policy]);

  const savedDraft = useMemo(() => {
    if (policy === null) return null;
    if (scope === "default") return { askTools: [...policy.default.askTools], browserActions: policy.default.browserActions };
    const entry = policy.clients[scope];
    if (entry === undefined || !overrideOn) return null;
    return { askTools: askToolsOf(entry, policy.default.askTools), browserActions: browserOf(entry, policy.default.browserActions) };
  }, [policy, scope, overrideOn]);

  const dirty = scope === "default" ? draft !== null && !sameDraft(draft, savedDraft) : overrideOn && draft !== null && !sameDraft(draft, savedDraft);
  const canSave = policy !== null && draft !== null && dirty && !policySaving && (scope === "default" || overrideOn);

  const toggleAskTool = (tool: string, checked: boolean) => {
    setDraft((current) => {
      if (current === null) return current;
      const next = checked ? [...new Set([...current.askTools, tool])] : current.askTools.filter((entry) => entry !== tool);
      return { ...current, askTools: next };
    });
    setPolicyNotice(null);
  };

  const savePolicy = async () => {
    if (policy === null || draft === null || !canSave) return;
    setPolicySaving(true);
    setPolicyError(null);
    setPolicyNotice(null);
    setPolicyConflict(null);
    const patch =
      scope === "default"
        ? { ask_tools: draft.askTools, browser_actions: draft.browserActions, expected_revision: policy.revision }
        : { client_key: scope, ask_tools: draft.askTools, browser_actions: draft.browserActions, expected_revision: policy.revision };
    const result = await setApprovalPolicy(patch, fetchFn);
    if (!alive.current) return;
    setPolicySaving(false);
    if (result.kind === "ok") {
      setPolicy(result.value);
      lastDraftKey.current = "";
      setPolicyNotice(`策略已保存 · 修订 ${result.value.revision}`);
      void props.onChanged();
      return;
    }
    if (result.serverCode === "policy_conflict" || result.code === "policy_conflict") {
      setPolicyConflict({ revision: result.revision ?? null, message: errorSentence("policy_conflict", result.reason, result.status) });
      return;
    }
    setPolicyError(errorSentence(result.serverCode ?? result.code, result.reason, result.status));
  };

  const reloadPolicy = () => {
    setPolicyConflict(null);
    setPolicyError(null);
    setPolicyNotice(null);
    lastDraftKey.current = "";
    setPolicyTick((value) => value + 1);
  };

  const extraAskTools = draft === null ? [] : draft.askTools.filter((tool) => !(DEFAULT_ASK_TOOLS as readonly string[]).includes(tool));

  // ── Profile switch ───────────────────────────────────────────────────────────────────────
  const changeProfile = async (clientKey: string, profile: AccessProfile) => {
    if (profileBusy !== null || clientsResult === null) return;
    setProfileBusy(clientKey);
    setProfileError(null);
    setProfileNotice(null);
    const result = await setClientProfile(clientKey, profile, fetchFn);
    if (!alive.current) return;
    setProfileBusy(null);
    if (result.kind === "ok") {
      setClientsRead((current) => {
        if (current === null || current.kind !== "ok") return current;
        return {
          kind: "ok",
          value: {
            ...current.value,
            clients: current.value.clients.map((client) =>
              client.clientKey === clientKey ? { ...client, profile: result.value.profile } : client
            )
          }
        };
      });
      setProfileNotice(`${clientKey} 的工具集已设为 ${result.value.profile === "full" ? "完整 full" : "核心 core"}`);
      void props.onChanged();
      return;
    }
    setProfileError(errorSentence(result.code, result.reason, result.status));
  };

  // ── Tokens ───────────────────────────────────────────────────────────────────────────────
  const tokenRows = tokens !== null ? tokens.tokens.filter((token) => token.kind !== "device") : [];
  const memberNames = useMemo(() => {
    const names = new Map<string, string>();
    for (const member of props.status?.members ?? []) names.set(member.id, member.name || member.id.slice(0, 10));
    return names;
  }, [props.status?.members]);

  const copy = async (key: string, value: string) => {
    const ok = await copyText(value);
    setCopied(ok ? key : null);
    if (ok) window.setTimeout(() => setCopied((current) => (current === key ? null : current)), 1600);
  };

  const submitMint = async () => {
    if (minting) return;
    const name = mintName.trim();
    const devices = mintDevices.filter((id) => (props.status?.members ?? []).some((member) => member.id === id));
    if (name === "") {
      setTokenError("请先填写令牌名称，再签发。未发送任何请求。");
      return;
    }
    if (devices.length === 0) {
      setTokenError("至少选择一台机器；不提供“全部机器”范围。未发送任何请求。");
      return;
    }
    setMinting(true);
    setTokenError(null);
    setTokenNotice(null);
    setCreatedToken(null);
    const expiry = mintExpiry === "" ? undefined : Number(mintExpiry);
    const result = await mintFleetToken(
      { name, deviceIds: devices, allowDestructive: mintDestructive, ...(expiry !== undefined && Number.isFinite(expiry) ? { expiresInS: expiry } : {}) },
      fetchFn
    );
    if (!alive.current) return;
    setMinting(false);
    if (result.kind === "ok") {
      const body = result.value as { token?: unknown; state?: unknown; pending_sync?: unknown } | null;
      const token = body !== null && typeof body.token === "string" ? body.token : "";
      setCreatedToken({ token, name, pendingSync: body !== null && (body.pending_sync === true || body.state === "pending_sync") });
      setMintName("");
      setMintDevices([]);
      setMintDestructive(false);
      setMintExpiry("");
      setTokensTick((value) => value + 1);
      void props.onChanged();
      return;
    }
    setTokenError(errorSentence(result.code, result.kind === "failed" ? result.reason : "", result.kind === "failed" ? result.status : 0));
  };

  const revokeToken = async (token: HostlessToken) => {
    if (revoking !== null) return;
    setRevoking(token.id);
    setTokenError(null);
    setTokenNotice(null);
    const result = await revokeFleetToken(token.id, fetchFn);
    if (!alive.current) return;
    setRevoking(null);
    setConfirmRevoke(null);
    if (result.kind === "ok") {
      const body = result.value as { already?: unknown; pending_sync?: unknown; state?: unknown } | null;
      setTokenNotice(
        body !== null && body.already === true
          ? "该令牌此前已撤销，已从列表移除。"
          : body !== null && (body.pending_sync === true || body.state === "pending_sync")
            ? "撤销待同步：其他机器同步后生效。"
            : "令牌已撤销；使用它的 AI 客户端立即失效。"
      );
      setTokensTick((value) => value + 1);
      void props.onChanged();
      return;
    }
    setTokenError(errorSentence(result.code, result.kind === "failed" ? result.reason : "", result.kind === "failed" ? result.status : 0));
  };

  const rotateTokens = async () => {
    if (rotating) return;
    setRotating(true);
    setTokenError(null);
    setTokenNotice(null);
    const result = await bumpEpoch(fetchFn);
    if (!alive.current) return;
    setRotating(false);
    setConfirmRotate(false);
    if (result.kind === "ok") {
      setTokenNotice("令牌世代已推进：所有现有舰队令牌失效，需要按新的世代重新签发。");
      setTokensTick((value) => value + 1);
      void props.onChanged();
      return;
    }
    setTokenError(errorSentence(result.code, result.kind === "failed" ? result.reason : "", result.kind === "failed" ? result.status : 0));
  };

  // ── Copy blocks ──────────────────────────────────────────────────────────────────────────
  const installPath = props.tokenFile ?? "";
  const installCommand = props.tokenCommand ?? "";
  const mcpSnippet = [
    "claude mcp add summrise --transport http \\",
    `  ${props.localEndpoint} \\`,
    '  --header "Authorization: Bearer <token>"'
  ].join("\n");

  const scopeEntries = knownClients;
  const pageOnline = policy?.pagePresent ?? null;

  return (
    <div className="d-access" data-lf-access="true" data-lf-access-mode="fleet" data-lf-fleet-page="access">
      <div className="d-access-head">
        <div>
          <h2>接入与策略</h2>
          <p>
            本机 AI 客户端的接入端点、工具集档案、确认策略与令牌；所有操作仅在本机页面生效，AI
            客户端不能读取或修改策略，也不能自行批准。
          </p>
        </div>
        <div className="d-access-status">
          <span className="tag ink">Local</span>
          {props.joined ? <span className="tag">Group: {props.groupName ?? "group"}</span> : <span className="tag">未加入群组</span>}
          <span className="tag amber" data-lf-access-pending-count={String(pendingCount)}>
            等待确认 {pendingCount}
          </span>
          <span className="d-muted" data-lf-access-role="true">
            {props.joined ? `本机角色：${roleWord(props.status?.role ?? "member")}` : `${props.thisName} · 仅本机`}
          </span>
        </div>
      </div>

      {/* ── 1. Endpoints ─────────────────────────────────────────────────────────────────── */}
      <section className="d-access-card" aria-labelledby="da-endpoints" data-lf-access-section="endpoints">
        <header className="d-access-card-head">
          <h3 id="da-endpoints">接入端点</h3>
          <span className="d-muted">AI 客户端只使用下表前两项；页面桥接不对外</span>
        </header>
        <div className="d-endpoint-grid">
          <div className="d-endpoint" data-lf-mcp-local="true">
            <div className="d-endpoint-title">
              <b>本机 /mcp</b>
              <span className="tag ink">Local</span>
            </div>
            <code>{props.localEndpoint}</code>
            <p>这台机器上的 AI 客户端使用本机安装令牌连接；工具集按凭据档案下发。</p>
            <button type="button" className="d-mini" data-lf-copy="mcp-local" onClick={() => void copy("mcp-local", props.localEndpoint)}>
              {copied === "mcp-local" ? "已复制" : "复制端点"}
            </button>
          </div>
          <div className="d-endpoint" data-lf-mcp-group="true">
            <div className="d-endpoint-title">
              <b>群组 /mcp/all</b>
              <span className="tag">Group</span>
            </div>
            <code className={props.joined ? undefined : "d-endpoint-placeholder"}>{props.joined ? props.groupEndpoint : "加入群组后可用"}</code>
            <p>
              {props.joined
                ? "舰队令牌按显式机器范围直达目标机器；目标机器本机页面负责确认与接管。"
                : "尚未加入群组：只有本机 /mcp 可用。加入后此处显示群组端点。"}
            </p>
            {props.joined && (
              <button type="button" className="d-mini" data-lf-copy="mcp-group" onClick={() => void copy("mcp-group", props.groupEndpoint)}>
                {copied === "mcp-group" ? "已复制" : "复制端点"}
              </button>
            )}
          </div>
          <div className="d-endpoint" data-lf-mcp-page="true">
            <div className="d-endpoint-title">
              <b>页面桥接 /api/local/mcp</b>
              <span className="tag">页面专用</span>
            </div>
            <code>{"/api/local/mcp"}</code>
            <p>仅本机页面使用，不对外，也不接受 AI 令牌；页面不需要登录。</p>
          </div>
          <div className="d-endpoint" data-lf-mcp-remote="true">
            <div className="d-endpoint-title">
              <b>远程页面桥接 /api/group/mcp</b>
              <span className="tag">页面专用</span>
            </div>
            <code>POST /api/group/mcp</code>
            <p>页面查看远程机器时由本机一跳直达目标；不经过中继，也不使用舰队令牌。</p>
          </div>
        </div>
        <div className="d-access-sub" data-lf-access-section="client-setup">
          <h4>本机客户端接入</h4>
          <div className="d-kv">
            <span>安装令牌文件</span>
            <code data-lf-token-file="true">{installPath !== "" ? installPath : "读取中…"}</code>
            {installPath !== "" && (
              <button type="button" className="d-mini" data-lf-copy="token-file" onClick={() => void copy("token-file", installPath)}>
                {copied === "token-file" ? "已复制" : "复制路径"}
              </button>
            )}
          </div>
          <div className="d-kv">
            <span>读取命令</span>
            <code data-lf-token-command="true">{installCommand !== "" ? installCommand : "—"}</code>
            {installCommand !== "" && (
              <button type="button" className="d-mini" data-lf-copy="token-command" onClick={() => void copy("token-command", installCommand)}>
                {copied === "token-command" ? "已复制" : "复制命令"}
              </button>
            )}
          </div>
          <pre className="d-snippet" data-lf-access-snippet="true">{mcpSnippet}</pre>
          <div className="d-access-row">
            <button type="button" className="d-mini" data-lf-copy="mcp-snippet" onClick={() => void copy("mcp-snippet", mcpSnippet)}>
              {copied === "mcp-snippet" ? "已复制" : "复制接入命令"}
            </button>
            <span className="d-muted">把 &lt;token&gt; 换成令牌文件内容；页面本身不需要登录、令牌或 Cookie。</span>
          </div>
        </div>
      </section>

      {/* ── 2. AI clients ────────────────────────────────────────────────────────────────── */}
      <section className="d-access-card" aria-labelledby="da-clients" data-lf-access-section="clients">
        <header className="d-access-card-head">
          <h3 id="da-clients">AI 客户端</h3>
          <span className="d-muted">
            {clientsLoading ? "正在读取客户端…" : `${knownClients.length} 个已知凭据 · clientInfo 仅作展示，不作身份或策略键`}
          </span>
        </header>
        {clientsUnavailable && (
          <div className="d-access-warn" role="status" data-lf-clients-needed="true">
            <b>客户端列表接口未就绪。</b> 页面需要后端提供 <code>GET /api/local/clients</code>（凭据、clientInfo、最近活动）与{" "}
            <code>POST /api/local/clients/profile</code>（工具集档案）。下方列表由策略文件中的凭据键推导，档案选择暂不可用。
            <button type="button" className="d-mini" data-lf-clients-retry="true" onClick={() => setClientsTick((value) => value + 1)}>
              重新读取
            </button>
          </div>
        )}
        {profileError !== null && (
          <div className="d-access-error" role="alert" data-lf-profile-error="true">
            {profileError}
          </div>
        )}
        {profileNotice !== null && (
          <div className="d-access-note" role="status" data-lf-profile-notice="true">
            {profileNotice}
          </div>
        )}
        <div className="d-client-list" data-lf-clients="true">
          {knownClients.length === 0 && !clientsLoading && (
            <p className="d-muted" data-lf-clients-empty="true">还没有 AI 客户端连接或凭据记录。使用上方端点接入后，这里会显示名称、版本、凭据与最近活动。</p>
          )}
          {knownClients.map((client) => {
            const live = clientRows.find((row) => row.clientKey === client.clientKey) ?? null;
            const profile = client.profile ?? "core";
            const disabled = clientsResult === null || profileBusy !== null;
            return (
              <div key={client.clientKey} className="d-client-row" data-lf-client-row={client.clientKey} data-lf-client-profile={profile}>
                <div className="d-client-main">
                  <div className="d-client-title">
                    <b>{client.label}</b>
                    {live !== null && live.client !== null && live.client.name !== "" && (
                      <span className="d-muted">
                        {live.client.name}
                        {live.client.version !== "" ? ` ${live.client.version}` : ""}
                      </span>
                    )}
                    {live !== null && (
                      <span className={"tag " + (live.connected ? "green" : "")} data-lf-client-conn={live.connected ? "connected" : "known"}>
                        {live.connected ? "已连接" : "已知"}
                      </span>
                    )}
                  </div>
                  <div className="d-client-meta">
                    <span>
                      凭据 <code>{client.clientKey}</code> · {credentialKindWord(client.credentialKind)}
                    </span>
                    <span data-lf-client-last-seen="true">
                      最近活动：{live?.lastSeenMs !== null && live?.lastSeenMs !== undefined ? formatMoment(live.lastSeenMs) : "尚未记录"}
                    </span>
                    <span data-lf-client-recent-task="true">
                      最近任务：{live?.recentTask !== null && live?.recentTask !== undefined ? `${live.recentTask.title || live.recentTask.id} · ${live.recentTask.state}` : "无"}
                    </span>
                  </div>
                </div>
                <div className="d-profile-switch" role="group" aria-label={`${client.clientKey} 的工具集档案`}>
                  <span className="d-muted">工具集</span>
                  {(["core", "full"] as const).map((option) => (
                    <button
                      key={option}
                      type="button"
                      className={"d-seg" + (profile === option ? " on" : "")}
                      data-lf-client-profile-btn={`${client.clientKey}:${option}`}
                      aria-pressed={profile === option}
                      disabled={disabled || profile === option}
                      onClick={() => void changeProfile(client.clientKey, option)}
                    >
                      {option === "core" ? "核心 core" : "完整 full"}
                    </button>
                  ))}
                </div>
              </div>
            );
          })}
        </div>
        <div className="d-profile-cards" data-lf-access-section="profile">
          {(["core", "full"] as const).map((which) => {
            const tools = profileTools(profiles, which);
            const count = which === "core" ? (profiles !== null ? profiles.core.length : PINNED_PROFILES.core.length) : profiles !== null ? profiles.full.length : PINNED_PROFILES.full.length;
            return (
              <div key={which} className="d-profile-card" data-lf-profile-card={which}>
                <div className="d-profile-head">
                  <b>{which === "core" ? "核心 core（默认）" : "完整 full（按凭据开启）"}</b>
                  <span className="tag">{count} 个工具</span>
                </div>
                <p>
                  {which === "core"
                    ? "默认下发给 AI 客户端的工作工具：任务、浏览器、终端、运行、文件、记忆、状态与屏幕。"
                    : "在核心之上增加管理工具：转发、监控、插件、进程、日志、重启与关闭浏览器。"}
                </p>
                <div className="d-tool-chips">
                  {tools.slice(0, which === "core" ? 14 : 10).map((tool) => (
                    <code key={tool}>{tool}</code>
                  ))}
                  {tools.length > (which === "core" ? 14 : 10) && <span className="d-muted">等 {tools.length} 个</span>}
                </div>
              </div>
            );
          })}
          <p className="d-muted d-profile-note" data-lf-profile-txn-note="true">
            档案只过滤 <code>tools/list</code>，不改变授权；<code>txn.*</code> 属于内部机制，永不下发给 AI，也不在此显示。令牌的 tools 白名单仍会二次过滤。
          </p>
        </div>
      </section>

      {/* ── 3. Confirmation policy ───────────────────────────────────────────────────────── */}
      <section className="d-access-card" aria-labelledby="da-policy" data-lf-access-section="policy">
        <header className="d-access-card-head">
          <h3 id="da-policy">确认策略</h3>
          <span className="d-muted">
            仅本机页面可修改 · AI 无法读取或更改
            {policy !== null && (
              <span data-lf-policy-revision={String(policy.revision)}> · 修订 {policy.revision}</span>
            )}
          </span>
        </header>

        {policyLoading && policy === null && <p className="d-muted" role="status">正在读取确认策略…</p>}
        {policyError !== null && (
          <div className="d-access-error" role="alert" data-lf-policy-error="true">
            {policyError}
            <button type="button" className="d-mini" data-lf-policy-retry="true" onClick={reloadPolicy}>
              重试
            </button>
          </div>
        )}
        {policy !== null && (
          <>
            {policy.fallback === "defaults" && (
              <div className="d-access-warn" role="status" data-lf-policy-fallback="true">
                <b>策略文件损坏或不可读，已回退为默认策略。</b> 回退只会多问，不会少问；保存任意修改后会用有效内容重写策略文件。
              </div>
            )}
            {policyConflict !== null && (
              <div className="d-access-error" role="alert" data-lf-policy-conflict="true" data-lf-policy-conflict-revision={String(policyConflict.revision ?? "")}>
                <b>策略冲突：</b>
                {policyConflict.message}
                {policyConflict.revision !== null && <> 服务器当前修订为 {policyConflict.revision}。</>}
                你的修改尚未保存，草稿仍保留；请先重新加载最新策略。
                <button type="button" className="d-mini" data-lf-policy-reload="true" onClick={reloadPolicy}>
                  重新加载策略
                </button>
              </div>
            )}
            {policyNotice !== null && (
              <div className="d-access-note" role="status" data-lf-policy-notice="true">
                {policyNotice}
              </div>
            )}
            {pageOnline === false && (
              <div className="d-access-warn" role="status" data-lf-policy-page-offline="true">
                本机页面当前未被检测为在线：AI 触发确认时可能直接返回 <code>approval_unavailable</code>，不会留下待确认项。
              </div>
            )}

            <div className="d-policy-scopes" role="tablist" aria-label="策略作用域">
              <button
                type="button"
                role="tab"
                aria-selected={scope === "default"}
                className={"d-scope" + (scope === "default" ? " on" : "")}
                data-lf-policy-scope="default"
                onClick={() => {
                  setScope("default");
                  setPolicyNotice(null);
                  setPolicyConflict(null);
                }}
              >
                默认策略
              </button>
              {scopeEntries
                .filter((entry) => entry.clientKey !== "install")
                .map((entry) => (
                  <button
                    key={entry.clientKey}
                    type="button"
                    role="tab"
                    aria-selected={scope === entry.clientKey}
                    className={"d-scope" + (scope === entry.clientKey ? " on" : "")}
                    data-lf-policy-scope={entry.clientKey}
                    onClick={() => {
                      setScope(entry.clientKey);
                      setPolicyNotice(null);
                      setPolicyConflict(null);
                    }}
                  >
                    {entry.clientKey}
                    {policy.clients[entry.clientKey] !== undefined ? " · 已覆写" : " · 跟随默认"}
                  </button>
                ))}
            </div>

            {scope !== "default" && (
              <label className="d-override-toggle" data-lf-policy-override-toggle="true">
                <input
                  type="checkbox"
                  checked={overrideOn}
                  onChange={(event) => {
                    setOverrideOn(event.target.checked);
                    setPolicyConflict(null);
                    setPolicyNotice(null);
                    lastDraftKey.current = "";
                  }}
                />
                为此凭据单独设置（不勾选则跟随默认策略）
              </label>
            )}

            {draft !== null && (scope === "default" || overrideOn) ? (
              <div className="d-policy-editor" data-lf-policy-editor="true">
                <div className="d-policy-block">
                  <div className="d-policy-block-head">
                    <b>需要先确认的工具</b>
                    <span className="d-muted">默认勾选 5 个破坏性工具；只读工具永不询问，不能加入此列表</span>
                  </div>
                  <div className="d-check-grid">
                    {DEFAULT_ASK_TOOLS.map((tool) => (
                      <label key={tool} className="d-check" data-lf-policy-tool={tool}>
                        <input
                          type="checkbox"
                          checked={draft.askTools.includes(tool)}
                          onChange={(event) => toggleAskTool(tool, event.target.checked)}
                        />
                        <span>
                          <code>{tool}</code>
                          <em>{TOOL_ASK_LABEL[tool]}</em>
                        </span>
                      </label>
                    ))}
                    {extraAskTools.map((tool) => (
                      <label key={tool} className="d-check" data-lf-policy-tool-extra={tool}>
                        <input type="checkbox" checked onChange={(event) => toggleAskTool(tool, event.target.checked)} />
                        <span>
                          <code>{tool}</code>
                          <em>其他已设为询问的工具</em>
                        </span>
                      </label>
                    ))}
                  </div>
                </div>
                <div className="d-policy-block">
                  <div className="d-policy-block-head">
                    <b>浏览器动作</b>
                    <span className="d-muted">open / navigate / eval / click / type 所属动作类</span>
                  </div>
                  <div className="d-radio-row" role="radiogroup" aria-label="浏览器动作策略">
                    {BROWSER_ACTIONS.map((option) => (
                      <label key={option.value} className={"d-radio" + (draft.browserActions === option.value ? " on" : "")} data-lf-policy-browser={option.value}>
                        <input
                          type="radio"
                          name={`browser-actions-${scope}`}
                          checked={draft.browserActions === option.value}
                          onChange={() => {
                            setDraft((current) => (current === null ? current : { ...current, browserActions: option.value }));
                            setPolicyNotice(null);
                          }}
                        />
                        <span>
                          <b>{option.label}</b>
                          <em>{option.hint}</em>
                        </span>
                      </label>
                    ))}
                  </div>
                </div>
                <div className="d-policy-foot">
                  <span className="d-muted">
                    {scope === "default"
                      ? "保存后写入默认策略；未单独设置的凭据都使用它。"
                      : overrideOn
                        ? `保存后写入凭据 ${scope} 的单独策略。`
                        : "当前跟随默认策略；勾选“为此凭据单独设置”后可保存覆写。"}
                    {dirty ? " · 有未保存的修改" : " · 已与服务器一致"}
                  </span>
                  <div className="d-access-row">
                    <button
                      type="button"
                      className="d-btn primary"
                      data-lf-policy-save="true"
                      disabled={!canSave}
                      onClick={() => void savePolicy()}
                    >
                      {policySaving ? "正在保存…" : "保存策略"}
                    </button>
                    <button
                      type="button"
                      className="d-mini"
                      data-lf-policy-reset="true"
                      disabled={!dirty || policySaving}
                      onClick={() => {
                        setDraft(effectiveDraft(policy, scope, overrideOn));
                        setPolicyNotice(null);
                      }}
                    >
                      还原
                    </button>
                    <button type="button" className="d-mini" data-lf-policy-reload="true" disabled={policyLoading || policySaving} onClick={reloadPolicy}>
                      重新读取
                    </button>
                  </div>
                </div>
              </div>
            ) : (
              <p className="d-muted" data-lf-policy-inherited="true">
                凭据 <code>{scope}</code> 目前跟随默认策略；勾选“为此凭据单独设置”后可修改并保存覆写。
              </p>
            )}
            <div className="d-policy-limits" data-lf-policy-limits="true">
              <span>同时等待确认上限 {policy.limits.maxPending}</span>
              <span>每凭据 {policy.limits.maxPendingPerHolder}</span>
              <span>每任务 {policy.limits.maxPendingPerTask}</span>
              <span>等待时长上限 {Math.round(policy.limits.ttlMaxMs / 1000)}s</span>
              <span>只读工具永不询问 · 被拒绝的授权不会被策略放行 · 每次调用单独确认，没有“总是允许”</span>
            </div>
          </>
        )}
      </section>

      {/* ── 4. Pending approvals + history ───────────────────────────────────────────────── */}
      <section className="d-access-card" aria-labelledby="da-approvals" data-lf-access-section="approvals">
        <header className="d-access-card-head">
          <h3 id="da-approvals">
            等待确认与历史 <span className="tag amber" data-lf-access-pending-tag="true">等待确认 {pendingCount}</span>
          </h3>
          <span className="d-muted">只有目标机器本机页面能确认 · AI 不能自行批准 · 仅本次调用 · 参数不可改</span>
        </header>
        <div className="d-approval-list" data-lf-access-pending-list="true">
          {pending.length === 0 ? (
            <p className="d-muted" data-lf-access-pending-empty="true">
              当前没有等待确认的调用。{pendingCount > 0 ? `顶栏与事件流报告等待确认 ${pendingCount} 个，正在同步列表。` : ""}
            </p>
          ) : (
            pending.map((approval) => {
              const remaining = approval.expiresAtMs !== null ? Math.max(0, Math.ceil((approval.expiresAtMs - tick) / 1000)) : null;
              return (
                <div key={approval.approvalId} className="d-approval-row pending" data-lf-access-pending={approval.approvalId} data-lf-access-pending-tool={approval.tool}>
                  <div className="d-approval-main">
                    <div className="d-approval-title">
                      <span className="tag amber">等待确认</span>
                      <code>{approval.tool}</code>
                      <span className="d-muted">
                        {approval.client !== null ? `${approval.client.name}${approval.client.version !== "" ? ` ${approval.client.version}` : ""}` : "未知客户端"}
                        {approval.taskId !== null ? ` · 任务 ${approval.taskId}` : ""}
                      </span>
                    </div>
                    <div className="d-approval-args">{approval.argsSummary || "（无可显示参数）"}</div>
                    <div className="d-muted">
                      {remaining !== null ? `预计 ${remaining}s 后过期` : "无倒计时"} · 在本机 AI 操作侧栏的调用卡片上选择
                      <b> 允许一次 </b>或<b> 拒绝</b>；远程页面只能查看，不能确认。
                    </div>
                  </div>
                </div>
              );
            })
          )}
        </div>
        {history.length > 0 && (
          <div className="d-history-list" data-lf-access-history="true">
            <div className="d-history-title">最近确认记录</div>
            {history.map((approval) => (
              <div key={approval.approvalId} className="d-history-row" data-lf-access-history-row={approval.approvalId} data-lf-access-history-state={approval.state}>
                <span className={"tag " + (approval.state === "allowed_once" ? "green" : approval.state === "denied" ? "red" : "")}>{approvalStateWord(approval.state)}</span>
                <code>{approval.tool}</code>
                <span className="d-history-args">{approval.argsSummary || "—"}</span>
                <span className="d-muted">{approval.decidedAtMs !== null ? formatMoment(approval.decidedAtMs) : "—"}</span>
              </div>
            ))}
          </div>
        )}
        <p className="d-muted d-approval-note" data-lf-access-approval-note="true">
          决策只发生在本机页面（回环 + 同源）；AI 的 MCP 通道没有确认路由，也拿不到 approval_id。策略与确认记录写入本机审计；想查看跨机器的调用记录，请前往{" "}
          <button type="button" className="d-link" data-lf-access-open-activity="true" onClick={props.onOpenActivity}>
            群组 Activity
          </button>
          。
        </p>
      </section>

      {/* ── 5. Tokens ────────────────────────────────────────────────────────────────────── */}
      <section className="d-access-card" aria-labelledby="da-tokens" data-lf-access-section="tokens">
        <header className="d-access-card-head">
          <h3 id="da-tokens">令牌</h3>
          <span className="d-muted">
            {props.joined ? "舰队令牌（/mcp/all）· 仅管理员可签发与撤销" : "本机安装令牌 · 加入群组后可管理舰队令牌"}
          </span>
        </header>

        <div className="d-access-sub">
          <h4>本机安装令牌</h4>
          <p className="d-muted">
            安装令牌保存在本机令牌文件，供本机 <code>/mcp</code> 的 AI 客户端使用；页面只显示路径与读取命令，不显示令牌内容，也不会把它发给任何远端。需要更换时请重新登记设备。
          </p>
          <div className="d-kv">
            <span>令牌文件</span>
            <code>{installPath !== "" ? installPath : "读取中…"}</code>
          </div>
        </div>

        {!props.joined && (
          <p className="d-muted" data-lf-access-tokens-local="true">
            当前仅本机使用，没有群组舰队令牌。加入群组后，管理员可在此为 AI 客户端签发带显式机器范围的舰队令牌。
          </p>
        )}

        {props.joined && !isAdmin && (
          <div className="d-access-gate" data-lf-access-admin-gate="member">
            <b>令牌管理仅群组管理员可见。</b> 成员页面不读取令牌列表；需要签发或撤销舰队令牌时，请由管理员在本机页面操作。
          </div>
        )}

        {isAdmin && (
          <>
            {tokensError !== null && (
              <div className="d-access-error" role="alert" data-lf-tokens-error="true">
                {tokensError}
                <button type="button" className="d-mini" data-lf-tokens-retry="true" onClick={() => setTokensTick((value) => value + 1)}>
                  重试
                </button>
              </div>
            )}
            {tokenNotice !== null && (
              <div className="d-access-note" role="status" data-lf-token-notice="true">
                {tokenNotice}
              </div>
            )}
            {tokenError !== null && (
              <div className="d-access-error" role="alert" data-lf-token-error="true">
                {tokenError}
              </div>
            )}
            {createdToken !== null && (
              <div className="d-token-reveal" data-lf-token-reveal="true">
                <div>
                  <b>令牌 “{createdToken.name}” 已签发，只显示这一次。</b>
                  <p className="d-muted">
                    {createdToken.pendingSync ? "该令牌待同步到其他机器；同步后生效。" : "请立即复制并交给 AI 客户端；关闭后无法再次查看。"}
                  </p>
                </div>
                <div className="d-access-row">
                  <code data-lf-token-value="true">{createdToken.token !== "" ? createdToken.token : "（后端未返回明文令牌）"}</code>
                  {createdToken.token !== "" && (
                    <button type="button" className="d-mini" data-lf-token-copy="true" onClick={() => void copy("created-token", createdToken.token)}>
                      {copied === "created-token" ? "已复制" : "复制令牌"}
                    </button>
                  )}
                  <button type="button" className="d-mini" data-lf-token-reveal-close="true" onClick={() => setCreatedToken(null)}>
                    我已保存
                  </button>
                </div>
              </div>
            )}

            <div className="d-token-form" data-lf-token-mint="true">
              <div className="d-policy-block-head">
                <b>签发舰队令牌</b>
                <span className="d-muted">必须显式选择至少一台机器；不提供“全部机器”范围</span>
              </div>
              <div className="d-token-fields">
                <label>
                  <span>令牌名称</span>
                  <input
                    type="text"
                    value={mintName}
                    maxLength={64}
                    placeholder="例如 laptop-agent"
                    data-lf-token-name="true"
                    onChange={(event) => setMintName(event.target.value)}
                  />
                </label>
                <label>
                  <span>有效期</span>
                  <select value={mintExpiry} data-lf-token-expiry="true" onChange={(event) => setMintExpiry(event.target.value)}>
                    {EXPIRY_OPTIONS.map((option) => (
                      <option key={option.value} value={option.value}>
                        {option.label}
                      </option>
                    ))}
                  </select>
                </label>
              </div>
              <fieldset className="d-token-devices">
                <legend>可到达的机器（显式范围）</legend>
                {(props.status?.members ?? []).map((member) => (
                  <label key={member.id} className="d-check" data-lf-token-device={member.id}>
                    <input
                      type="checkbox"
                      checked={mintDevices.includes(member.id)}
                      onChange={(event) =>
                        setMintDevices((current) => (event.target.checked ? [...new Set([...current, member.id])] : current.filter((id) => id !== member.id)))
                      }
                    />
                    <span>
                      <b>{member.name || member.id.slice(0, 12)}</b> <code>{member.id.slice(0, 12)}</code>
                      {member.isSelf ? <em>本机</em> : null}
                    </span>
                  </label>
                ))}
              </fieldset>
              <label className="d-check d-token-destructive" data-lf-token-allow-destructive="true">
                <input type="checkbox" checked={mintDestructive} onChange={(event) => setMintDestructive(event.target.checked)} />
                <span>
                  <b>允许破坏性操作</b>
                  <em>勾选后令牌可执行破坏性工具；否则敏感调用按目标机器确认策略询问</em>
                </span>
              </label>
              <div className="d-access-row">
                <button type="button" className="d-btn primary" data-lf-token-mint-submit="true" disabled={minting} onClick={() => void submitMint()}>
                  {minting ? "正在签发…" : "签发令牌"}
                </button>
                <span className="d-muted">破坏性操作默认不勾选；令牌与操作写入群组审计，最近使用时间不逐令牌记录（见 Activity）。</span>
              </div>
            </div>

            <div className="d-token-list" data-lf-token-list="true">
              <div className="d-history-title">
                现有舰队令牌 {tokensLoading ? "· 正在读取…" : tokens !== null ? `· ${tokenRows.length} 个` : ""}
              </div>
              {tokens !== null && tokenRows.length === 0 && !tokensLoading && (
                <p className="d-muted" data-lf-token-empty="true">还没有舰队令牌。签发后 AI 客户端可凭它访问所选机器上的 /mcp/all。</p>
              )}
              {tokenRows.map((token) => {
                const expired = token.expiresMs !== null && token.expiresMs <= tick;
                return (
                  <div key={token.id} className="d-token-row" data-lf-token-row={token.id} data-lf-token-state={token.revoked ? "revoked" : expired ? "expired" : "active"}>
                    <div className="d-token-main">
                      <div className="d-token-title">
                        <b data-lf-token-row-name="true">{token.name}</b>
                        <span className={"tag " + (token.revoked ? "red" : expired ? "amber" : "green")}>
                          {token.revoked ? "已撤销" : expired ? "已过期" : "有效"}
                        </span>
                        <span className="d-muted">id {token.id.slice(0, 12)}</span>
                      </div>
                      <div className="d-token-meta">
                        <span>范围：{token.deviceIds.length > 0 ? token.deviceIds.map((id) => memberNames.get(id) ?? id.slice(0, 10)).join("、") : "—"}</span>
                        <span>破坏性操作：{token.allowDestructive === true ? "允许" : "不允许（按确认策略）"}</span>
                        <span>有效期：{token.expiresMs !== null ? formatMoment(token.expiresMs) : "永久"}</span>
                        <span>最近使用：不逐令牌记录（见 Activity）</span>
                      </div>
                    </div>
                    <div className="d-token-actions">
                      {confirmRevoke === token.id ? (
                        <>
                          <button
                            type="button"
                            className="d-btn danger"
                            data-lf-token-confirm-revoke="true"
                            disabled={revoking === token.id}
                            onClick={() => void revokeToken(token)}
                          >
                            {revoking === token.id ? "正在撤销…" : "确认撤销"}
                          </button>
                          <button type="button" className="d-mini" onClick={() => setConfirmRevoke(null)}>
                            取消
                          </button>
                        </>
                      ) : (
                        <button
                          type="button"
                          className="d-btn"
                          data-lf-token-revoke={token.id}
                          disabled={token.revoked || revoking !== null}
                          onClick={() => setConfirmRevoke(token.id)}
                        >
                          撤销
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>

            <div className="d-token-rotate" data-lf-token-rotate-box="true">
              <div>
                <b>轮换全部舰队令牌</b>
                <p className="d-muted">
                  推进令牌世代会使所有现有舰队令牌立即失效（含已签发未过期的）；之后需要重新签发。当前世代：
                  <code data-lf-token-epoch="true">{props.status?.tokenEpoch ?? "—"}</code>
                </p>
              </div>
              {confirmRotate ? (
                <div className="d-access-row">
                  <button type="button" className="d-btn danger" data-lf-token-rotate-confirm="true" disabled={rotating} onClick={() => void rotateTokens()}>
                    {rotating ? "正在轮换…" : "确认轮换"}
                  </button>
                  <button type="button" className="d-mini" onClick={() => setConfirmRotate(false)}>
                    取消
                  </button>
                </div>
              ) : (
                <button type="button" className="d-btn" data-lf-token-rotate="true" onClick={() => setConfirmRotate(true)}>
                  轮换全部令牌
                </button>
              )}
            </div>
          </>
        )}

        {props.joined && (
          <div className="d-access-row d-access-foot">
            <button type="button" className="d-mini" data-lf-access-open-group="true" onClick={props.onOpenGroupPanel}>
              打开群组面板
            </button>
            <button type="button" className="d-mini" data-lf-access-open-recovery="true" onClick={props.onOpenRecovery}>
              恢复与管理员变更
            </button>
            <span className="d-muted">管理员变更需要共同签署；恢复由离线锚点密钥签署。</span>
          </div>
        )}
      </section>
    </div>
  );
}

export default DAccess;
