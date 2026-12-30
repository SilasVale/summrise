/**
 * Access, in the Option D Chinese voice for the local page (final contract §5/§9; PRODUCT.md
 * "Access"): six parts, with the pending-approval linkage in the fifth —
 *
 *   1. 接入端点   `/mcp`, `/mcp/all`, `/api/local/mcp`, `/api/group/mcp` (full width) + copy all;
 *   2. AI 客户端   known credentials from `GET /api/local/clients` (display attribution only),
 *                  per-credential tools profile (`core` default / `full`) and recent activity;
 *   3. 确认策略   the device-local policy from `GET|POST /api/local/approvals/policy` with
 *                  revision CAS, conflict reload, corrupt-fallback note and per-credential
 *                  overrides; AI can never read or edit it;
 *   4. 本机安装令牌   install token path/command/setup example (never the plaintext token);
 *   5. 等待确认与历史   pending approvals from the page's event feed, plus
 *                  recent decisions; only the target machine's local page can decide;
 *   6. 群组令牌   (admin only) group token mint/reveal/revoke and token-epoch rotation.
 *
 * Bounded reads only: policy / clients / approvals / tokens are read once when the surface opens
 * and again only on an explicit Retry, conflict reload, per-section refresh, or a changed
 * `refreshSignal` from the page header. Nothing polls. The page sends no token, cookie or
 * credential; the backend route requires the loopback same-origin page gate.
 */
import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import "./dAccessPage.css";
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
import { useTr } from "./locale";
import { trayStopOrResume } from "./trayCopy";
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

/** Closed read-only set mirrored from the device's approval-policy validation: these tools never
 *  ask and must not be offered by the add-tool picker (the backend would reject them). */
const READ_ONLY_TOOL_NAMES: ReadonlySet<string> = new Set([
  "state.get",
  "host.facts",
  "terminal.list",
  "terminal.read",
  "terminal.screen",
  "browser.list",
  "browser.screenshot",
  "browser.cast",
  "files.read",
  "files.list",
  "runs.list",
  "runs.get",
  "runs.status",
  "memory.search",
  "memory.list",
  "memory.export",
  "monitor.list",
  "monitor.status",
  "forward.list",
  "plugins.list",
  "plugins.inspect",
  "plugins.logs",
  "system.process_list",
  "journal.read",
  "journal.day",
  "journal.get",
  "task.status",
  "task.list",
  "screen.capture"
]);

type Tr = (zh: string, en: string) => string;

type ErrorInfo = { code: string | null; reason: string; status: number };

type TokenNoticeState = { kind: "revoked"; already: boolean; pendingSync: boolean } | { kind: "epoch_bumped" };

type ClientDraft = { clientKey: string; label: string; credentialKind: string; profile: AccessProfile | null };

type PolicyDraft = { askTools: string[]; browserActions: AiBrowserPolicy };

type PolicyConflict = { revision: number | null; error: ErrorInfo };

export type DAccessProps = {
  /** Inline page mode: the page shell owns the h1/description; only the status strip stays here. */
  pageMode?: boolean;
  /**
   * Increment-only refresh signal from the page header's `刷新` button. `DAccess` remembers the
   * value it mounted with; when the prop advances to a higher number it re-runs every bounded read
   * this page owns in place — approval policy, AI clients, pending/history approvals, and group
   * tokens (joined admins only; members never read token state). A same or lower value is ignored,
   * and mounting with any value does not trigger an extra read (the initial reads already run).
   * Reads keep valid data and show errors when a refresh fails; nothing polls. Endpoint and token
   * file facts come from the shell's snapshot/status props, so the page-header handler reloads
   * `/api/panel` alongside incrementing this signal (status-derived endpoints follow the shell's
   * existing group-status refresh).
   */
  refreshSignal?: number;
  joined: boolean;
  groupName: string | null;
  thisId: string | null;
  thisName: string;
  status: HostlessStatus | null;
  localEndpoint: string;
  groupEndpoint: string;
  tokenFile: string | null;
  tokenCommand: string | null;
  /** Pending approvals from the page's event state. */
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

/**
 * Whether a policy scope needs an approval surface: a non-empty `ask_tools`, or browser actions
 * that are not `allow` (`ask` and `inherit` can both ask). The 2.2.14+ workbench renders no
 * approval card, so the Access page warns about such a scope instead of letting it look normal.
 */
function needsApprovalSurface(askTools: readonly string[], browserActions: AiBrowserPolicy): boolean {
  return askTools.length > 0 || browserActions !== "allow";
}

function approvalStateWord(state: string, tr: Tr): string {
  switch (state) {
    case "allowed_once":
      return tr("已允许一次", "Allowed once");
    case "denied":
      return tr("已拒绝", "Denied");
    case "expired":
      return tr("已过期", "Expired");
    case "cancelled":
      return tr("已取消", "Cancelled");
    case "unavailable":
      return tr("不可用", "Unavailable");
    default:
      return tr("等待确认", "Awaiting approval");
  }
}

function credentialKindWord(kind: string, tr: Tr): string {
  switch (kind) {
    case "install_token":
    case "install":
      return tr("本机安装令牌", "Local install token");
    case "fleet_token":
      return tr("群组令牌", "Group token");
    case "principal":
      return tr("便携主体", "Portable principal");
    case "grant":
      return tr("旧版授权", "Legacy grant");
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

function errorSentence(error: ErrorInfo, tr: Tr): string {
  const { code, reason, status } = error;
  switch (code) {
    case "policy_conflict":
      return tr("策略已被其他页面修改，本次修改未保存。", "The policy was changed by another page; this change was not saved.");
    case "invalid_policy":
      return tr(
        "策略未通过校验：只读工具不能加入询问列表，或字段超出限制。",
        "The policy failed validation: read-only tools cannot be added to the ask list, or a field exceeds its limit."
      );
    case "audit_unavailable":
      return tr(
        "审计日志当前不可写，策略未更改；请检查数据目录后重试。",
        "The audit log is not writable right now, so the policy was not changed; check the data directory and retry."
      );
    case "rate_limited":
      return tr("操作过于频繁，请稍后重试。", "Too many requests; try again later.");
    case "not_available":
      return status === 404
        ? tr("本机后端尚未提供该接口。", "This machine's backend does not offer this endpoint yet.")
        : tr("本机后端暂不可用。", "This machine's backend is temporarily unavailable.");
    case "network":
      return tr(
        "本机后端没有应答，请确认设备仍在运行后重试。",
        "This machine's backend did not respond; check that the device is still running and retry."
      );
    case "group_unavailable":
      return tr("群组状态暂不可用，令牌列表未读取。", "Group state is unavailable; the token list was not read.");
    case "token_name_missing":
      return tr("请先填写令牌名称，再签发。未发送任何请求。", "Enter a token name before issuing. No request was sent.");
    case "token_device_missing":
      return tr(
        "至少选择一台机器；不提供“全部机器”范围。未发送任何请求。",
        'Select at least one machine; there is no "all machines" scope. No request was sent.'
      );
    default:
      return reason !== "" ? reason : tr(`请求失败（HTTP ${status}）`, `Request failed (HTTP ${status})`);
  }
}

function profileTools(profiles: { core: string[]; full: string[] } | null, which: AccessProfile): string[] {
  const source = profiles ?? PINNED_PROFILES;
  return withoutTxn(which === "core" ? source.core : source.full);
}

function relativeMoment(ms: number, now: number, tr: Tr): string {
  const elapsed = Math.max(0, now - ms);
  if (elapsed < 60_000) return tr("刚刚", "just now");
  if (elapsed < 3_600_000) return tr(`${Math.floor(elapsed / 60_000)} 分钟前`, `${Math.floor(elapsed / 60_000)} min ago`);
  if (elapsed < 86_400_000) return tr(`${Math.floor(elapsed / 3_600_000)} 小时前`, `${Math.floor(elapsed / 3_600_000)} h ago`);
  return formatMoment(ms);
}

function offlineLabel(lastSeenMs: number | null, now: number, tr: Tr): string {
  if (lastSeenMs === null) return tr("离线（已知凭据）", "Offline (known credential)");
  const elapsed = Math.max(0, now - lastSeenMs);
  if (elapsed < 60_000) return tr("离线 不到 1 分钟", "Offline <1 min");
  if (elapsed < 3_600_000) return tr(`离线 ${Math.floor(elapsed / 60_000)} 分钟`, `Offline ${Math.floor(elapsed / 60_000)} min`);
  if (elapsed < 86_400_000) return tr(`离线 ${Math.floor(elapsed / 3_600_000)} 小时`, `Offline ${Math.floor(elapsed / 3_600_000)} h`);
  return tr(`离线 ${Math.floor(elapsed / 86_400_000)} 天`, `Offline ${Math.floor(elapsed / 86_400_000)} d`);
}

function localRoleWord(role: string | undefined, tr: Tr): string {
  if (role === "admin") return tr("管理员", "Admin");
  if (role === "member") return tr("成员", "Member");
  return tr("读取中…", "Reading…");
}

export function DAccess(props: DAccessProps) {
  const { fetchFn } = props;
  const tr = useTr();
  const toolAskLabel = useMemo<Record<string, string>>(
    () => ({
      "terminal.write": tr("向 Terminal 写入内容", "Write content to Terminal"),
      "runs.exec": tr("执行命令 / 运行任务", "Execute commands / run tasks"),
      "files.write": tr("写入文件", "Write files"),
      "files.mkdir": tr("新建目录", "Create directories"),
      "host.restart": tr("重启设备服务", "Restart device service")
    }),
    [tr]
  );
  const browserActions = useMemo(
    () => [
      {
        value: "allow" as AiBrowserPolicy,
        label: tr("允许", "Allow"),
        hint: tr("浏览器动作默认直接执行（推荐）", "Browser actions run immediately by default (recommended)")
      },
      {
        value: "ask" as AiBrowserPolicy,
        label: tr("每次确认", "Ask each time"),
        hint: tr("每个浏览器动作都需要确认；本页面无确认入口时会快速失败", "Every browser action requires approval; fails fast when this page has no approval card")
      },
      {
        value: "inherit" as AiBrowserPolicy,
        label: tr("跟随工具默认", "Use tool default"),
        hint: tr("按工具自身的敏感级别决定", "Decided by each tool's sensitivity level")
      }
    ],
    [tr]
  );
  const expiryOptions = useMemo(
    () => [
      { value: "", label: tr("永久有效", "Never expires") },
      { value: "86400", label: tr("1 天", "1 day") },
      { value: "604800", label: tr("7 天", "7 days") },
      { value: "2592000", label: tr("30 天", "30 days") }
    ],
    [tr]
  );
  const [tick, setTick] = useState(() => Date.now());
  const alive = useRef(true);

  // ── Bounded reads on open ────────────────────────────────────────────────────────────────
  const [policy, setPolicy] = useState<AiApprovalPolicy | null>(null);
  const [policyLoading, setPolicyLoading] = useState(true);
  const [policyError, setPolicyError] = useState<ErrorInfo | null>(null);
  const [policyErrorPhase, setPolicyErrorPhase] = useState<"read" | "save" | null>(null);
  const [policyNotice, setPolicyNotice] = useState<{ revision: number } | null>(null);
  const [policyConflict, setPolicyConflict] = useState<PolicyConflict | null>(null);
  const [policySaving, setPolicySaving] = useState(false);
  const [policyTick, setPolicyTick] = useState(0);

  const [clientsRead, setClientsRead] = useState<AccessResult<AccessClientsRead> | null>(null);
  const [clientsLoading, setClientsLoading] = useState(true);
  const [clientsReloadError, setClientsReloadError] = useState<ErrorInfo | null>(null);
  const clientsValid = useRef(false);
  const [clientsTick, setClientsTick] = useState(0);
  const [profileBusy, setProfileBusy] = useState<string | null>(null);
  const [profileError, setProfileError] = useState<ErrorInfo | null>(null);
  const [profileNotice, setProfileNotice] = useState<{ clientKey: string; profile: AccessProfile } | null>(null);

  const [approvalRead, setApprovalRead] = useState<AiApproval[]>([]);
  const [approvalsLoading, setApprovalsLoading] = useState(true);
  const [approvalsError, setApprovalsError] = useState<ErrorInfo | null>(null);
  const [approvalsTick, setApprovalsTick] = useState(0);

  const [tokens, setTokens] = useState<HostlessTokens | null>(null);
  const [tokensLoading, setTokensLoading] = useState(false);
  const [tokensError, setTokensError] = useState<ErrorInfo | null>(null);
  const [tokensTick, setTokensTick] = useState(0);
  const [tokenNotice, setTokenNotice] = useState<TokenNoticeState | null>(null);
  const [tokenError, setTokenError] = useState<ErrorInfo | null>(null);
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
  const [copyState, setCopyState] = useState<{ key: string; ok: boolean } | null>(null);
  const copyTimer = useRef<number | null>(null);
  const refreshAllRequested = useRef(false);
  const refreshSignal = props.refreshSignal ?? 0;
  const lastRefreshSignal = useRef(refreshSignal);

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

  // 1) Policy: one read on open, again only on Retry / conflict reload / header refresh.
  //    A failed refresh keeps the loaded policy and any draft; the error stays visible.
  useEffect(() => {
    let live = true;
    setPolicyLoading(true);
    void getApprovalPolicy(fetchFn).then((result) => {
      if (!live || !alive.current) return;
      setPolicyLoading(false);
      if (result.kind !== "ok") {
        setPolicyError({ code: result.serverCode ?? result.code, reason: result.reason, status: result.status });
        setPolicyErrorPhase("read");
        return;
      }
      setPolicyError(null);
      setPolicyErrorPhase(null);
      setPolicyConflict(null);
      if (refreshAllRequested.current) {
        refreshAllRequested.current = false;
        setPolicyNotice(null);
      }
      setPolicy(result.value);
    });
    return () => {
      live = false;
    };
  }, [fetchFn, policyTick]);

  // 2) Clients: one read on open; a 404 degrades to the credentials named by the policy. A failed
  //    manual refresh keeps the last valid list and reports the error instead of blanking it.
  useEffect(() => {
    let live = true;
    setClientsLoading(true);
    void readAccessClients(fetchFn).then((result) => {
      if (!live || !alive.current) return;
      setClientsLoading(false);
      if (result.kind === "ok") {
        clientsValid.current = true;
        setClientsReloadError(null);
        setClientsRead(result);
        return;
      }
      if (clientsValid.current) {
        setClientsReloadError({ code: result.code, reason: result.reason, status: result.status });
        return;
      }
      setClientsRead(result);
    });
    return () => {
      live = false;
    };
  }, [fetchFn, clientsTick]);

  // 3) Pending/history: one bounded approvals read; event state wins for known ids. A failed
  //    refresh keeps the merged list and shows the error; it never drops pending event state.
  useEffect(() => {
    let live = true;
    setApprovalsLoading(true);
    void listApprovals(undefined, fetchFn).then((result) => {
      if (!live || !alive.current) return;
      setApprovalsLoading(false);
      if (result.kind !== "ok") {
        setApprovalsError({ code: result.serverCode ?? result.code, reason: result.reason, status: result.status });
        return;
      }
      setApprovalsError(null);
      setApprovalRead([...result.value.pending, ...result.value.recent]);
    });
    return () => {
      live = false;
    };
  }, [fetchFn, approvalsTick]);

  // 4) Group tokens: admin only; a member issues no token read at all. A failed refresh keeps the
  //    last valid list on screen alongside the error.
  useEffect(() => {
    if (!isAdmin) {
      setTokens(null);
      setTokensError(null);
      setTokensLoading(false);
      return;
    }
    let live = true;
    setTokensLoading(true);
    void readHostlessTokens(fetchFn).then((result) => {
      if (!live || !alive.current) return;
      setTokensLoading(false);
      if (result.kind === "ok") {
        setTokensError(null);
        setTokens(result.value);
        return;
      }
      setTokensError(
        result.kind === "unavailable"
          ? { code: "group_unavailable", reason: "", status: 0 }
          : { code: result.code, reason: result.reason, status: result.status }
      );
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
    rows.push({ clientKey: "install", label: tr("本机 AI（/mcp）", "Local AI (/mcp)"), credentialKind: "install_token", profile: null });
    seen.add("install");
    if (policy !== null) {
      for (const [key, entry] of Object.entries(policy.clients)) {
        if (seen.has(key)) continue;
        seen.add(key);
        rows.push({ clientKey: key, label: entry.label ?? key, credentialKind: clientKeyKind(key), profile: null });
      }
    }
    return rows;
  }, [clientsResult, policy, tr]);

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
    setPolicyErrorPhase(null);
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
      setPolicyErrorPhase(null);
      lastDraftKey.current = "";
      setPolicyNotice({ revision: result.value.revision });
      void props.onChanged();
      return;
    }
    if (result.serverCode === "policy_conflict" || result.code === "policy_conflict") {
      setPolicyConflict({
        revision: result.revision ?? null,
        error: { code: "policy_conflict", reason: result.reason, status: result.status }
      });
      return;
    }
    setPolicyError({ code: result.serverCode ?? result.code, reason: result.reason, status: result.status });
    setPolicyErrorPhase("save");
  };

  const reloadPolicy = () => {
    setPolicyConflict(null);
    setPolicyError(null);
    setPolicyErrorPhase(null);
    setPolicyNotice(null);
    lastDraftKey.current = "";
    setPolicyTick((value) => value + 1);
  };

  const extraAskTools = draft === null ? [] : draft.askTools.filter((tool) => !(DEFAULT_ASK_TOOLS as readonly string[]).includes(tool));

  // A2: this build's workbench exposes no approval card and declares `approval_ui=0` on its
  // `/events` connection. Warn while the default policy, the current scope's saved policy, or the
  // edited draft still asks (non-empty ask_tools or browser actions other than allow): such calls
  // fail fast with `approval_unavailable` instead of waiting for a decision this UI cannot render.
  const approvalSurfaceRisk = useMemo(() => {
    if (policy === null) return false;
    if (needsApprovalSurface(policy.default.askTools, policy.default.browserActions)) return true;
    const savedCurrent = effectiveDraft(policy, scope, overrideOn);
    if (needsApprovalSurface(savedCurrent.askTools, savedCurrent.browserActions)) return true;
    return draft !== null && needsApprovalSurface(draft.askTools, draft.browserActions);
  }, [policy, scope, overrideOn, draft, effectiveDraft]);

  /** Tools the add-tool picker may offer: non-read-only, known, and not already shown as a chip. */
  const askCandidates = useMemo(() => {
    const known = new Set<string>([...profileTools(profiles, "core"), ...profileTools(profiles, "full")]);
    const active = new Set<string>(draft?.askTools ?? []);
    return [...known]
      .filter((tool) => !READ_ONLY_TOOL_NAMES.has(tool) && !active.has(tool) && !(DEFAULT_ASK_TOOLS as readonly string[]).includes(tool))
      .sort();
  }, [profiles, draft]);

  const addAskTool = (tool: string) => {
    if (tool === "" || draft === null) return;
    setDraft((current) => (current === null ? current : { ...current, askTools: [...new Set([...current.askTools, tool])] }));
    setPolicyNotice(null);
  };

  // Header refresh: re-run every bounded read this page owns, in place. The shell's refresh
  // handler reloads the local snapshot props (token file / fallback endpoint facts) alongside
  // incrementing the signal; status-derived endpoints follow the shell's existing status refresh.
  // DAccess itself owns policy, clients, approvals and group tokens. A same/lower signal is
  // ignored so repeated renders never trigger reads, and mounting never double-reads.
  const refreshAll = useCallback(() => {
    refreshAllRequested.current = true;
    setPolicyTick((value) => value + 1);
    setClientsTick((value) => value + 1);
    setApprovalsTick((value) => value + 1);
    if (isAdmin) setTokensTick((value) => value + 1);
  }, [isAdmin]);

  useEffect(() => {
    if (refreshSignal <= lastRefreshSignal.current) {
      lastRefreshSignal.current = Math.max(lastRefreshSignal.current, refreshSignal);
      return;
    }
    lastRefreshSignal.current = refreshSignal;
    refreshAll();
  }, [refreshSignal, refreshAll]);

  const reloadClients = () => {
    setClientsTick((value) => value + 1);
  };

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
      setProfileNotice({ clientKey, profile: result.value.profile });
      void props.onChanged();
      return;
    }
    setProfileError({ code: result.code, reason: result.reason, status: result.status });
  };

  // ── Tokens ───────────────────────────────────────────────────────────────────────────────
  const tokenRows = tokens !== null ? tokens.tokens.filter((token) => token.kind !== "device") : [];
  const defaultToolCount = tokens?.defaultToolCount ?? 60;
  const memberNames = useMemo(() => {
    const names = new Map<string, string>();
    for (const member of props.status?.members ?? []) names.set(member.id, member.name || member.id.slice(0, 10));
    return names;
  }, [props.status?.members]);

  const copy = async (key: string, value: string) => {
    if (copyTimer.current !== null) {
      window.clearTimeout(copyTimer.current);
      copyTimer.current = null;
    }
    if (value === "") {
      setCopyState({ key, ok: false });
      copyTimer.current = window.setTimeout(() => setCopyState((current) => (current?.key === key ? null : current)), 4000);
      return;
    }
    const ok = await copyText(value);
    if (!alive.current) return;
    setCopyState({ key, ok });
    copyTimer.current = window.setTimeout(
      () => setCopyState((current) => (current?.key === key ? null : current)),
      ok ? 1600 : 4000
    );
  };

  useEffect(
    () => () => {
      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
    },
    []
  );

  const submitMint = async () => {
    if (minting) return;
    const name = mintName.trim();
    const devices = mintDevices.filter((id) => (props.status?.members ?? []).some((member) => member.id === id));
    if (name === "") {
      setTokenError({ code: "token_name_missing", reason: "", status: 0 });
      return;
    }
    if (devices.length === 0) {
      setTokenError({ code: "token_device_missing", reason: "", status: 0 });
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
    setTokenError({
      code: result.code,
      reason: result.kind === "failed" ? result.reason : "",
      status: result.kind === "failed" ? result.status : 0
    });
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
      setTokenNotice({
        kind: "revoked",
        already: body !== null && body.already === true,
        pendingSync: body !== null && (body.pending_sync === true || body.state === "pending_sync")
      });
      setTokensTick((value) => value + 1);
      void props.onChanged();
      return;
    }
    setTokenError({
      code: result.code,
      reason: result.kind === "failed" ? result.reason : "",
      status: result.kind === "failed" ? result.status : 0
    });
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
      setTokenNotice({ kind: "epoch_bumped" });
      setTokensTick((value) => value + 1);
      void props.onChanged();
      return;
    }
    setTokenError({
      code: result.code,
      reason: result.kind === "failed" ? result.reason : "",
      status: result.kind === "failed" ? result.status : 0
    });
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
  const nowMs = Date.now();
  const busy = policyLoading || clientsLoading || approvalsLoading || tokensLoading;
  const roleText = props.joined
    ? tr(`本机角色：${localRoleWord(props.status?.role, tr)}`, `Local role: ${localRoleWord(props.status?.role, tr)}`)
    : tr("未加入群组", "Not in a group");

  const statusChips = (
    <>
      {props.pageMode && (
        <span className="tag ink" data-lf-access-current="true">
          {tr("接入与策略", "Access & policy")}
        </span>
      )}
      <span className="tag">Local</span>
      {props.joined ? (
        <>
          <span className="tag" data-lf-access-group="true">
            {`Group: ${props.groupName ?? tr("未知", "unknown")}`}
          </span>
          <span
            className="tag"
            data-lf-access-role="true"
            data-lf-access-role-value={props.status?.role ?? "unknown"}
            data-lf-access-joined="true"
          >
            {roleText}
          </span>
        </>
      ) : (
        <span className="tag" data-lf-access-role="true" data-lf-access-role-value="none" data-lf-access-joined="false">
          {tr("未加入群组", "Not in a group")}
        </span>
      )}
      {pendingCount > 0 ? (
        <span className="tag amber" data-lf-access-pending-count={String(pendingCount)} role="status">
          {tr(`等待确认 ${pendingCount}`, `Awaiting approval ${pendingCount}`)}
        </span>
      ) : (
        <span hidden data-lf-access-pending-count="0" />
      )}
    </>
  );

  const copyLabel = (key: string, idle: string): string => {
    if (copyState === null || copyState.key !== key) return idle;
    return copyState.ok ? tr("已复制", "Copied") : tr("复制失败", "Copy failed");
  };
  const copyLive =
    copyState === null
      ? ""
      : copyState.ok
        ? tr("已复制到剪贴板", "Copied to clipboard")
        : tr("复制失败：请手动选择文本并复制", "Copy failed: select the text and copy it manually");

  const onPolicyScopeKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const target = event.target as HTMLElement | null;
    if (target === null || target.getAttribute("role") !== "tab") return;
    const tabs = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
    const index = tabs.indexOf(target as HTMLButtonElement);
    if (index < 0) return;
    let next = index;
    if (event.key === "ArrowRight") next = (index + 1) % tabs.length;
    else if (event.key === "ArrowLeft") next = (index - 1 + tabs.length) % tabs.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = tabs.length - 1;
    else return;
    event.preventDefault();
    tabs[next]?.focus();
    tabs[next]?.click();
  };

  const endpointCopyLines: string[] = [];
  if (props.localEndpoint !== "") endpointCopyLines.push(`${tr("本机 /mcp", "Local /mcp")}: ${props.localEndpoint}`);
  if (props.joined && props.groupEndpoint !== "") endpointCopyLines.push(`${tr("群组 /mcp/all", "Group /mcp/all")}: ${props.groupEndpoint}`);
  endpointCopyLines.push(`${tr("页面桥接", "Page bridge")}: /api/local/mcp`);
  if (props.joined) endpointCopyLines.push(`${tr("远程页面桥接", "Remote page bridge")}: POST /api/group/mcp`);
  const copyAllEndpointsText = endpointCopyLines.join("\n");

  const policyStatus: { kind: string; label: string; tone: string } | null =
    policyConflict !== null
      ? { kind: "conflict", label: tr("需要重新加载", "Reload needed"), tone: "amber" }
      : policySaving
        ? { kind: "saving", label: tr("保存中…", "Saving…"), tone: "" }
        : policyError !== null && policyErrorPhase === "save"
          ? { kind: "save-error", label: tr("保存失败，重试", "Save failed, retry"), tone: "red" }
          : policyError !== null
            ? { kind: "read-error", label: tr("读取失败，重试", "Read failed, retry"), tone: "red" }
            : policyLoading && policy === null
              ? { kind: "loading", label: tr("读取中…", "Reading…"), tone: "" }
              : policy !== null && dirty
                ? { kind: "dirty", label: tr("有未保存修改", "Unsaved changes"), tone: "amber" }
                : policy !== null
                  ? { kind: "saved", label: tr("已保存", "Saved"), tone: "green" }
                  : null;

  return (
    <div
      className={"d-access" + (props.pageMode ? " d-access-page" : "")}
      data-lf-access="true"
      data-lf-access-mode={props.pageMode ? "page" : "fleet"}
      data-lf-fleet-page={props.pageMode ? undefined : "access"}
      data-lf-access-page={props.pageMode ? "true" : undefined}
      data-lf-access-busy={busy ? "true" : "false"}
      data-lf-access-refresh-signal={String(refreshSignal)}
    >
      {props.pageMode ? (
        <div
          className="d-access-strip"
          data-lf-access-strip="true"
          role="group"
          aria-label={tr("接入与策略状态", "Access & policy status")}
        >
          <div className="d-access-strip-chips">
            {statusChips}
            {busy && (
              <span className="d-access-busy" role="status" data-lf-access-busy-indicator="true">
                {tr("同步中…", "Refreshing…")}
              </span>
            )}
          </div>
          <span className="d-access-strip-note" data-lf-access-strip-note="true">
            <LockGlyph />
            {tr("仅本机页面可修改 · AI 客户端不能读取或更改策略", "Editable only on this machine's local page · AI clients cannot read or change the policy")}
          </span>
        </div>
      ) : (
        <div className="d-access-head">
          <div>
            <h2>{tr("接入与策略", "Access & policy")}</h2>
            <p>
              {tr(
                "本机 AI 客户端的接入端点、工具集档案、确认策略与令牌；所有操作仅在本机页面生效，AI 客户端不能读取或修改策略，也不能自行批准。此版本没有逐次审批入口：需要确认的调用会立即失败（approval_unavailable）。",
                "Endpoints, tools profiles, confirmation policy and tokens for AI clients on this machine. All actions take effect only on this machine's local page; AI clients cannot read or change the policy or approve their own calls."
              )}
            </p>
          </div>
          <div className="d-access-status">
            {statusChips}
            {busy && (
              <span className="d-access-busy" role="status">
                {tr("同步中…", "Refreshing…")}
              </span>
            )}
          </div>
        </div>
      )}

      <span className="d-sr-only" role="status" aria-live="polite" data-lf-copy-live="true">
        {copyLive}
      </span>

      {copyState !== null && !copyState.ok && (
        <div className="d-access-error d-access-copy-error" role="alert" data-lf-copy-error={copyState.key}>
          {tr(
            "复制失败：浏览器未允许写入剪贴板，请手动选择对应文本并复制。",
            "Copy failed: the browser did not allow clipboard access; select the text and copy it manually."
          )}
        </div>
      )}

      {/* ── 1. Endpoints (full width) ────────────────────────────────────────────────────── */}
      <section className="d-access-card" aria-labelledby="da-endpoints" data-lf-access-section="endpoints">
        <header className="d-access-card-head">
          <div className="d-access-title-group">
            <SectionIcon kind="link" />
            <div className="d-access-title-text">
              <h3 id="da-endpoints">{tr("接入端点", "Access endpoints")}</h3>
              <p className="d-access-desc">
                {tr(
                  "AI 客户端只使用下表前两项；页面桥接不对外，也不接受 AI 令牌。",
                  "AI clients use only the first two entries below; page bridges are not exposed and do not accept AI tokens."
                )}
              </p>
            </div>
          </div>
          <div className="d-access-head-actions">
            <button
              type="button"
              className="d-mini"
              data-lf-access-copy-all="true"
              data-lf-copy="endpoints-all"
              aria-label={tr("复制全部端点", "Copy all endpoints")}
              onClick={() => void copy("endpoints-all", copyAllEndpointsText)}
            >
              {copyLabel("endpoints-all", tr("复制全部端点", "Copy all endpoints"))}
            </button>
          </div>
        </header>
        <div className="d-endpoint-grid">
          <div className="d-endpoint" data-lf-mcp-local="true">
            <div className="d-endpoint-title">
              <b>{tr("本机 /mcp", "Local /mcp")}</b>
              <span className="tag">{tr("本机 AI", "Local AI")}</span>
              <code className="d-endpoint-route">/mcp</code>
            </div>
            <div className="d-endpoint-value-row">
              <code className="d-endpoint-value">{props.localEndpoint !== "" ? props.localEndpoint : tr("未配置", "Not configured")}</code>
              <button
                type="button"
                className="d-mini"
                data-lf-copy="mcp-local"
                aria-label={tr("复制端点：本机 /mcp", "Copy endpoint: Local /mcp")}
                disabled={props.localEndpoint === ""}
                onClick={() => void copy("mcp-local", props.localEndpoint)}
              >
                {copyLabel("mcp-local", tr("复制端点", "Copy endpoint"))}
              </button>
            </div>
            <p>
              {tr(
                "这台机器上的 AI 客户端使用本机安装令牌连接；工具集按凭据档案下发。",
                "AI clients on this machine connect with the local install token; tools ship according to each credential's profile."
              )}
            </p>
          </div>
          <div className={"d-endpoint" + (props.joined ? "" : " is-unavailable")} data-lf-mcp-group="true">
            <div className="d-endpoint-title">
              <b>{tr("群组 /mcp/all", "Group /mcp/all")}</b>
              <span className="tag">{tr("群组 AI", "Group AI")}</span>
              <code className="d-endpoint-route">/mcp/all</code>
            </div>
            <div className="d-endpoint-value-row">
              <code className={"d-endpoint-value" + (props.joined ? "" : " d-endpoint-placeholder")}>
                {props.joined ? (props.groupEndpoint !== "" ? props.groupEndpoint : tr("未读取到群组端点", "Group endpoint not read")) : tr("加入群组后可用", "Available after joining a group")}
              </code>
              {props.joined && (
                <button
                  type="button"
                  className="d-mini"
                  data-lf-copy="mcp-group"
                  aria-label={tr("复制端点：群组 /mcp/all", "Copy endpoint: Group /mcp/all")}
                  disabled={props.groupEndpoint === ""}
                  onClick={() => void copy("mcp-group", props.groupEndpoint)}
                >
                  {copyLabel("mcp-group", tr("复制端点", "Copy endpoint"))}
                </button>
              )}
            </div>
            <p>
              {props.joined
                ? tr(
                    `群组令牌按显式机器范围访问目标机器；本页没有审批或接管入口。停止或恢复 AI：${trayStopOrResume(tr)}。`,
                    `Group tokens reach the target machine through an explicit machine scope; this page has no approval or takeover control. To stop or resume the AI: ${trayStopOrResume(tr)}.`
                  )
                : tr("尚未加入群组：只有本机 /mcp 可用。加入后此处显示群组端点。", "Not in a group yet: only local /mcp is available. The group endpoint appears here after you join.")}
            </p>
          </div>
          <div className="d-endpoint" data-lf-mcp-page="true">
            <div className="d-endpoint-title">
              <b>{tr("页面桥接", "Page bridge")}</b>
              <span className="tag">{tr("页面专用", "Page only")}</span>
              <code className="d-endpoint-route">/api/local/mcp</code>
            </div>
            <div className="d-endpoint-value-row">
              <code className="d-endpoint-value">/api/local/mcp</code>
              <button
                type="button"
                className="d-mini"
                data-lf-copy="mcp-page"
                aria-label={tr("复制路径：页面桥接", "Copy path: Page bridge")}
                onClick={() => void copy("mcp-page", "/api/local/mcp")}
              >
                {copyLabel("mcp-page", tr("复制路径", "Copy path"))}
              </button>
            </div>
            <p>
              {tr(
                "仅本机页面使用，不对外，也不接受 AI 令牌；页面本身不需要登录。",
                "Used only by this machine's local page; not exposed and does not accept AI tokens. The page itself requires no sign-in."
              )}
            </p>
          </div>
          <div className={"d-endpoint" + (props.joined ? "" : " is-unavailable")} data-lf-mcp-remote="true">
            <div className="d-endpoint-title">
              <b>{tr("远程页面桥接", "Remote page bridge")}</b>
              <span className="tag">{tr("页面专用", "Page only")}</span>
              <code className="d-endpoint-route">POST /api/group/mcp</code>
            </div>
            <div className="d-endpoint-value-row">
              <code className={"d-endpoint-value" + (props.joined ? "" : " d-endpoint-placeholder")}>
                {props.joined ? "POST /api/group/mcp" : tr("加入群组后可用", "Available after joining a group")}
              </code>
              {props.joined && (
                <button
                  type="button"
                  className="d-mini"
                  data-lf-copy="mcp-remote"
                  aria-label={tr("复制路径：远程页面桥接", "Copy path: Remote page bridge")}
                  onClick={() => void copy("mcp-remote", "POST /api/group/mcp")}
                >
                  {copyLabel("mcp-remote", tr("复制路径", "Copy path"))}
                </button>
              )}
            </div>
            <p>
              {props.joined
                ? tr(
                    "页面查看远程机器时由本机一跳直达目标；不经过中继，也不使用群组令牌。",
                    "When the page views a remote machine, this machine reaches it in one hop; no relay and no group token."
                  )
                : tr(
                    "尚未加入群组：远程页面桥接不可用。加入群组后可查看远程机器。",
                    "Not in a group yet: the remote page bridge is unavailable. Join a group to view remote machines."
                  )}
            </p>
          </div>
        </div>
      </section>

      {/* ── 2. AI clients (8) ────────────────────────────────────────────────────────────── */}
      <section className="d-access-card" aria-labelledby="da-clients" data-lf-access-section="clients">
        <header className="d-access-card-head">
          <div className="d-access-title-group">
            <SectionIcon kind="spark" />
            <div className="d-access-title-text">
              <h3 id="da-clients">{tr("AI 客户端", "AI clients")}</h3>
              <p className="d-access-desc">
                {tr(
                  "已知凭据与工具集档案；名称仅作展示归因，不作为身份或权限依据。",
                  "Known credentials and tools profiles; names are display attribution only, not identity or permission."
                )}
              </p>
            </div>
          </div>
          <div className="d-access-head-actions">
            {clientsLoading && (
              <span className="d-access-busy" role="status">
                {tr("读取中…", "Reading…")}
              </span>
            )}
            <button
              type="button"
              className="d-mini"
              data-lf-clients-refresh="true"
              data-lf-access-refresh-clients="true"
              aria-label={tr("刷新 AI 客户端", "Refresh AI clients")}
              disabled={clientsLoading}
              onClick={reloadClients}
            >
              {tr("刷新", "Refresh")}
            </button>
          </div>
        </header>
        {clientsUnavailable && (
          <div className="d-access-warn" role="status" data-lf-clients-needed="true">
            <b>{tr("客户端列表接口未就绪。", "Client list endpoint not available.")}</b>{" "}
            {tr("页面需要后端提供", "The page needs the backend to provide")} <code>GET /api/local/clients</code>
            {tr("（凭据、clientInfo、最近活动）与", " (credentials, clientInfo, recent activity) and")} <code>POST /api/local/clients/profile</code>
            {tr("（工具集档案）。下方列表由策略文件中的凭据键推导，档案选择暂不可用。", " (tools profile). The list below is derived from credential keys in the policy file; profile switching is unavailable for now. ")}
            <button type="button" className="d-mini" data-lf-clients-retry="true" onClick={reloadClients}>
              {tr("重新读取", "Reload")}
            </button>
          </div>
        )}
        {clientsReloadError !== null && (
          <div className="d-access-error" role="alert" data-lf-clients-error="true">
            {errorSentence(clientsReloadError, tr)}
            <button type="button" className="d-mini" data-lf-clients-retry="true" onClick={reloadClients}>
              {tr("重试", "Retry")}
            </button>
          </div>
        )}
        {profileError !== null && (
          <div className="d-access-error" role="alert" data-lf-profile-error="true">
            {errorSentence(profileError, tr)}
          </div>
        )}
        {profileNotice !== null && (
          <div className="d-access-note" role="status" data-lf-profile-notice="true">
            {tr(
              `${profileNotice.clientKey} 的工具集已设为 ${profileNotice.profile === "full" ? "完整 full" : "核心 core"}`,
              `${profileNotice.clientKey} tools profile set to ${profileNotice.profile === "full" ? "full" : "core"}`
            )}
          </div>
        )}
        <div className="d-client-list" data-lf-clients="true">
          {knownClients.length === 0 && !clientsLoading && (
            <p className="d-muted" data-lf-clients-empty="true">
              {tr(
                "还没有 AI 客户端连接过这台机器。请先生成安装令牌，再按「本机安装令牌」的指引把 AI 客户端接入本机 /mcp。",
                "No AI client has connected to this machine yet. Generate the install token, then connect the client to local /mcp using the Local install token section."
              )}
            </p>
          )}
          {knownClients.map((client) => {
            const live = clientRows.find((row) => row.clientKey === client.clientKey) ?? null;
            const profile = client.profile ?? "core";
            const disabled = clientsResult === null || profileBusy !== null;
            const clientInfo =
              live?.client !== null && live?.client !== undefined && live.client.name !== ""
                ? `${live.client.name}${live.client.version !== "" ? ` ${live.client.version}` : ""}`
                : "";
            const secondary = clientInfo !== "" && !client.label.includes(live?.client?.name ?? "") ? clientInfo : "";
            const conn = live === null ? null : live.connected ? "connected" : live.lastSeenMs !== null ? "offline" : "known";
            const scopeToken = live !== null && live.credentialKind === "fleet_token" ? tokenRows.find((token) => token.id === live.credentialId) : undefined;
            return (
              <div key={client.clientKey} className="d-client-row" data-lf-client-row={client.clientKey} data-lf-client-profile={profile}>
                <div className="d-client-main">
                  <div className="d-client-title">
                    <b>{client.label}</b>
                    {secondary !== "" && <span className="d-muted">{secondary}</span>}
                    {live !== null && (
                      <span className={"tag " + (live.connected ? "green" : "")} data-lf-client-conn={conn ?? "known"}>
                        {live.connected ? tr("已连接", "Connected") : offlineLabel(live.lastSeenMs, nowMs, tr)}
                      </span>
                    )}
                  </div>
                  <div className="d-client-meta">
                    <span>
                      {tr("凭据", "Credential")} <code>{client.clientKey}</code> · {credentialKindWord(client.credentialKind, tr)}
                    </span>
                    {scopeToken !== undefined && scopeToken.deviceIds.length > 0 && (
                      <span data-lf-client-scope="true">
                        {tr("范围：", "Scope: ")}
                        {scopeToken.deviceIds.map((id) => memberNames.get(id) ?? id.slice(0, 10)).join(tr("、", ", "))}
                      </span>
                    )}
                    <span data-lf-client-last-seen="true">
                      {tr("最近活动：", "Last activity: ")}
                      {live?.lastSeenMs !== null && live?.lastSeenMs !== undefined ? relativeMoment(live.lastSeenMs, nowMs, tr) : tr("尚未记录", "Not recorded yet")}
                    </span>
                    <span data-lf-client-recent-task="true">
                      {tr("最近任务：", "Last task: ")}
                      {live?.recentTask !== null && live?.recentTask !== undefined ? `${live.recentTask.title || live.recentTask.id} · ${live.recentTask.state}` : tr("无", "None")}
                    </span>
                  </div>
                </div>
                <div className="d-profile-switch" role="group" aria-label={tr(`${client.clientKey} 的工具集档案`, `Tools profile for ${client.clientKey}`)}>
                  <span className="d-muted">{tr("工具集", "Tools profile")}</span>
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
                      {option === "core" ? tr("核心 core", "Core") : tr("完整 full", "Full")}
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
            const count = tools.length;
            return (
              <div key={which} className="d-profile-card" data-lf-profile-card={which}>
                <div className="d-profile-head">
                  <b>{which === "core" ? tr("核心 core（默认）", "Core (default)") : tr("完整 full（按凭据开启）", "Full (enabled per credential)")}</b>
                  <span className="tag">{tr(`${count} 个工具`, `${count} tool${count === 1 ? "" : "s"}`)}</span>
                </div>
                <p>
                  {which === "core"
                    ? tr("默认下发给 AI 客户端的工作工具：任务、浏览器、终端、运行、文件、记忆、状态与屏幕。", "Work tools sent to AI clients by default: tasks, browser, terminal, runs, files, memory, state and screen.")
                    : tr("在核心之上增加管理工具：转发、监控、插件读取/检查/日志、进程、日志、重启与关闭浏览器。", "Adds management tools on top of core: forwards, monitors, plugin read/inspect/logs, processes, logs, restart and closing the browser.")}
                </p>
                <div className="d-tool-chips">
                  {tools.slice(0, which === "core" ? 14 : 10).map((tool) => (
                    <code key={tool}>{tool}</code>
                  ))}
                  {tools.length > (which === "core" ? 14 : 10) && <span className="d-muted">{tr(`等 ${tools.length} 个`, `${tools.length} tools in total`)}</span>}
                </div>
              </div>
            );
          })}
          <p className="d-muted d-profile-note" data-lf-profile-note="true">
            {tr(
              "core 为默认工具集；full 按凭据开启，增加管理与诊断工具。切换档案会在下一次工具列表读取时生效，AI 无法自行更改。",
              "core is the default tools profile; full is enabled per credential and adds management and diagnostic tools. A profile switch takes effect on the next tools/list read; AI cannot change it itself."
            )}
          </p>
          <p className="d-muted d-profile-note" data-lf-profile-plugin-note="true">
            {tr(
              "插件安装、移除与重启仅在本机页面（本机 · 工具）可用；完整 full 令牌也不能通过 MCP 安装插件。插件以设备用户身份运行未沙箱代码（服务以 SYSTEM 运行时即 SYSTEM），只安装可信代码。",
              "Plugin install, remove and restart are available only on this local page (Machine · Tools); a full token cannot install plugins over MCP. Plugins run unsandboxed code as the device user (SYSTEM when the service runs as SYSTEM) — install only trusted code."
            )}
          </p>
          <p className="d-muted d-profile-note" data-lf-profile-txn-note="true">
            {tr("档案只过滤 ", "The profile only filters ")}
            <code>tools/list</code>
            {tr("，不改变授权；", ", and does not change authorization; ")}
            <code>txn.*</code>
            {tr(" 属于内部机制，永不下发给 AI，也不在此显示。令牌的 tools 白名单仍会二次过滤。", " is internal machinery, never sent to AI and never shown here. A token's tools allowlist still filters again.")}
          </p>
        </div>
      </section>

      {/* ── 3. Confirmation policy (8) ───────────────────────────────────────────────────── */}
      <section className="d-access-card" aria-labelledby="da-policy" data-lf-access-section="policy">
        <header className="d-access-card-head">
          <div className="d-access-title-group">
            <SectionIcon kind="shield" />
            <div className="d-access-title-text">
              <h3 id="da-policy">{tr("确认策略", "Confirmation policy")}</h3>
              <p className="d-access-desc">
                {tr(
                  "哪些调用需要确认；策略修改立即生效。",
                  "Which calls need confirmation; policy changes take effect immediately."
                )}
              </p>
              <p className="d-access-subdesc">
                {tr("仅本机页面可修改 · AI 无法读取或更改", "Editable only on this machine's local page · AI cannot read or change it")}
                {policy !== null && (
                  <span data-lf-policy-revision={String(policy.revision)}>{tr(` · 修订 ${policy.revision}`, ` · revision ${policy.revision}`)}</span>
                )}
              </p>
            </div>
          </div>
          {policyStatus !== null && (
            <div className="d-access-head-actions">
              <span className={"tag " + policyStatus.tone} data-lf-policy-status={policyStatus.kind}>
                {policyStatus.label}
              </span>
            </div>
          )}
        </header>

        {policyLoading && policy === null && (
          <p className="d-muted" role="status">
            {tr("正在读取确认策略…", "Reading confirmation policy…")}
          </p>
        )}
        {policyError !== null && (
          <div className="d-access-error" role="alert" data-lf-policy-error="true">
            {errorSentence(policyError, tr)}
            <button type="button" className="d-mini" data-lf-policy-retry="true" onClick={reloadPolicy}>
              {tr("重试", "Retry")}
            </button>
          </div>
        )}
        {policy !== null && (
          <>
            {policy.fallback === "defaults" && (
              <div className="d-access-warn" role="status" data-lf-policy-fallback="true">
                <b>{tr("策略文件损坏或不可读，已回退为默认策略。", "The policy file is corrupt or unreadable; fell back to the default policy.")}</b>
                {tr(" 回退只会多问，不会少问；保存任意修改后会用有效内容重写策略文件。", " The fallback can only ask more, never less; saving any change rewrites the policy file with valid content.")}
              </div>
            )}
            {approvalSurfaceRisk && (
              <div className="d-access-warn" role="status" data-lf-policy-approval-unavailable="true">
                <b>{tr("本界面的 AI 工作台没有逐次确认入口。", "This build's AI workbench has no approval card.")}</b>
                {tr(" 默认或当前范围只要仍有需要确认的规则（", " While the default or current scope still has confirmation rules (")}
                <code>ask_tools</code>
                {tr(" 非空，或 ", " non-empty, or ")}
                <code>browser_actions</code>
                {tr(" 不是 ", " is not ")}
                <code>allow</code>
                {tr("），命中的调用会立即以 ", "), matching calls fail immediately with ")}
                <code>approval_unavailable</code>
                {tr(" 失败，不会等待或留下待确认项。请清空 ", " instead of waiting or leaving a pending item. Clear ")}
                <code>ask_tools</code>
                {tr("，并把浏览器动作设为 ", " and set browser actions to ")}
                <code>allow</code>
                {tr("；策略编辑器保留以兼容旧版本与 API。", "; the policy editor stays for compatibility with older versions and the API.")}
              </div>
            )}
            {policyConflict !== null && (
              <div className="d-access-error" role="alert" data-lf-policy-conflict="true" data-lf-policy-conflict-revision={String(policyConflict.revision ?? "")}>
                <b>{tr("策略冲突：", "Policy conflict: ")}</b>
                {errorSentence(policyConflict.error, tr)}
                {policyConflict.revision !== null && tr(` 服务器当前修订为 ${policyConflict.revision}。`, ` The server revision is ${policyConflict.revision}.`)}
                {tr("你的修改尚未保存，草稿仍保留；请先重新加载最新策略。", " Your changes are not saved yet and the draft is kept; reload the latest policy first. ")}
                <button type="button" className="d-mini" data-lf-policy-reload="true" onClick={reloadPolicy}>
                  {tr("重新加载策略", "Reload policy")}
                </button>
              </div>
            )}
            {policyNotice !== null && (
              <div className="d-access-note" role="status" data-lf-policy-notice="true">
                {tr(`策略已保存 · 修订 ${policyNotice.revision}`, `Policy saved · revision ${policyNotice.revision}`)}
              </div>
            )}
            {pageOnline === false && (
              <div className="d-access-warn" role="status" data-lf-policy-page-offline="true">
                {tr("本机页面当前未被检测为在线：AI 触发确认时可能直接返回 ", "This machine's local page is not detected as online: when AI triggers an approval, it may return ")}
                <code>approval_unavailable</code>
                {tr("，不会留下待确认项。", " directly without leaving a pending item.")}
              </div>
            )}

            <div
              className="d-policy-scopes"
              role="tablist"
              aria-label={tr("策略作用域", "Policy scope")}
              onKeyDown={onPolicyScopeKeyDown}
            >
              <button
                type="button"
                role="tab"
                aria-selected={scope === "default"}
                aria-controls="da-policy-panel"
                tabIndex={scope === "default" ? 0 : -1}
                className={"d-scope" + (scope === "default" ? " on" : "")}
                data-lf-policy-scope="default"
                onClick={() => {
                  setScope("default");
                  setPolicyNotice(null);
                  setPolicyConflict(null);
                }}
              >
                {tr("默认策略", "Default policy")}
              </button>
              {scopeEntries
                .filter((entry) => entry.clientKey !== "install")
                .map((entry) => (
                  <button
                    key={entry.clientKey}
                    type="button"
                    role="tab"
                    aria-selected={scope === entry.clientKey}
                    aria-controls="da-policy-panel"
                    tabIndex={scope === entry.clientKey ? 0 : -1}
                    className={"d-scope" + (scope === entry.clientKey ? " on" : "")}
                    data-lf-policy-scope={entry.clientKey}
                    onClick={() => {
                      setScope(entry.clientKey);
                      setPolicyNotice(null);
                      setPolicyConflict(null);
                    }}
                  >
                    {entry.clientKey}
                    {policy.clients[entry.clientKey] !== undefined ? tr(" · 已覆写", " · overridden") : tr(" · 跟随默认", " · inherits default")}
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
                {tr("为此凭据单独设置（不勾选则跟随默认策略）", "Set separately for this credential (unchecked inherits the default policy)")}
              </label>
            )}

            <div id="da-policy-panel" role="tabpanel" aria-label={tr("策略编辑", "Policy editor")}>
            {draft !== null && (scope === "default" || overrideOn) ? (
              <div className="d-policy-editor" data-lf-policy-editor="true">
                <div className="d-policy-block">
                  <div className="d-policy-block-head">
                    <b>{tr("调用前必须询问", "Ask before running")}</b>
                    <span className="d-muted">
                      {tr(
                        "只读工具不会列入；这些工具的下一次调用需要确认，本页面无确认入口时会快速失败。",
                        "Read-only tools are never listed; the next call to these tools requires confirmation and fails fast when this page has no approval card."
                      )}
                    </span>
                  </div>
                  <div className="d-check-grid d-ask-chips">
                    {DEFAULT_ASK_TOOLS.map((tool) => (
                      <label key={tool} className="d-check d-ask-chip" data-lf-policy-tool={tool} title={toolAskLabel[tool]}>
                        <input
                          type="checkbox"
                          checked={draft.askTools.includes(tool)}
                          onChange={(event) => toggleAskTool(tool, event.target.checked)}
                        />
                        <span>
                          <code>{tool}</code>
                          {draft.askTools.includes(tool) && (
                            <i className="d-ask-x" aria-hidden="true">
                              ×
                            </i>
                          )}
                          <em>{toolAskLabel[tool]}</em>
                        </span>
                      </label>
                    ))}
                    {extraAskTools.map((tool) => (
                      <label key={tool} className="d-check d-ask-chip" data-lf-policy-tool-extra={tool} title={toolAskLabel[tool] ?? tr("其他已设为询问的工具", "Other tools set to ask")}>
                        <input type="checkbox" checked onChange={(event) => toggleAskTool(tool, event.target.checked)} />
                        <span>
                          <code>{tool}</code>
                          <i className="d-ask-x" aria-hidden="true">
                            ×
                          </i>
                          <em>{toolAskLabel[tool] ?? tr("其他已设为询问的工具", "Other tools set to ask")}</em>
                        </span>
                      </label>
                    ))}
                    <label className="d-ask-add" data-lf-policy-add-tool-wrap="true">
                      <span className="d-sr-only">{tr("添加需要确认的工具", "Add a tool that must ask")}</span>
                      <select
                        className="d-ask-add-select"
                        data-lf-policy-add-tool="true"
                        value=""
                        disabled={askCandidates.length === 0}
                        onChange={(event) => {
                          addAskTool(event.target.value);
                          event.target.value = "";
                        }}
                      >
                        <option value="">{tr("+ 添加工具", "+ Add tool")}</option>
                        {askCandidates.map((tool) => (
                          <option key={tool} value={tool}>
                            {tool}
                          </option>
                        ))}
                      </select>
                    </label>
                  </div>
                  {draft.askTools.length === 0 && (
                    <p className="d-muted d-ask-empty" data-lf-policy-ask-empty="true">
                      {tr("当前没有需要预先询问的工具。", "No tools currently require prior confirmation.")}
                    </p>
                  )}
                </div>
                <div className="d-policy-block">
                  <div className="d-policy-block-head">
                    <b>{tr("浏览器动作", "Browser actions")}</b>
                    <span className="d-muted">
                      {tr(
                        "允许：浏览器动作直接执行（推荐）；每次确认：每个页面动作需要确认，本页面无确认入口时会快速失败。",
                        "Allow: browser actions run directly (recommended); Ask each time: every page action requires approval and fails fast when this page has no approval card."
                      )}
                    </span>
                  </div>
                  <div className="d-radio-row" role="radiogroup" aria-label={tr("浏览器动作策略", "Browser action policy")}>
                    {browserActions.map((option) => (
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
                      ? tr("保存后写入默认策略；未单独设置的凭据都使用它。", "Saving writes the default policy; credentials without a separate setting use it.")
                      : overrideOn
                        ? tr(`保存后写入凭据 ${scope} 的单独策略。`, `Saving writes a separate policy for credential ${scope}.`)
                        : tr("当前跟随默认策略；勾选“为此凭据单独设置”后可保存覆写。", 'Currently inherits the default policy; check "Set separately for this credential" to save an override.')}
                    {dirty ? tr(" · 有未保存的修改", " · unsaved changes") : tr(" · 已与服务器一致", " · matches server")}
                  </span>
                  <div className="d-access-row">
                    <button
                      type="button"
                      className="d-btn primary"
                      data-lf-policy-save="true"
                      disabled={!canSave}
                      onClick={() => void savePolicy()}
                    >
                      {policySaving ? tr("正在保存…", "Saving…") : tr("保存策略", "Save policy")}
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
                      {tr("还原", "Reset")}
                    </button>
                    <button type="button" className="d-mini" data-lf-policy-reload="true" disabled={policyLoading || policySaving} onClick={reloadPolicy}>
                      {tr("重新读取", "Reload")}
                    </button>
                  </div>
                </div>
              </div>
            ) : (
              <p className="d-muted" data-lf-policy-inherited="true">
                {tr("凭据", "Credential")} <code>{scope}</code>
                {tr(" 目前跟随默认策略；勾选“为此凭据单独设置”后可修改并保存覆写。", ' currently inherits the default policy; check "Set separately for this credential" to edit and save an override.')}
              </p>
            )}
            </div>
            <div className="d-policy-limits" data-lf-policy-limits="true">
              <span>{tr(`同时等待确认上限 ${policy.limits.maxPending}`, `Awaiting approval limit ${policy.limits.maxPending}`)}</span>
              <span>{tr(`每凭据 ${policy.limits.maxPendingPerHolder}`, `Per credential ${policy.limits.maxPendingPerHolder}`)}</span>
              <span>{tr(`每任务 ${policy.limits.maxPendingPerTask}`, `Per task ${policy.limits.maxPendingPerTask}`)}</span>
              <span>{tr(`等待时长上限 ${Math.round(policy.limits.ttlMaxMs / 1000)}s`, `Max wait ${Math.round(policy.limits.ttlMaxMs / 1000)}s`)}</span>
              <span>
                {tr(
                  "只读工具永不询问 · 被拒绝的授权不会被策略放行 · 每次调用单独确认，没有“总是允许”",
                  'Read-only tools never ask · Denied authorizations are not overridden by policy · Each call is confirmed separately; no "always allow"'
                )}
              </span>
            </div>
            <p className="d-muted d-policy-footnote" data-lf-policy-footnote="true">
              {tr(
                "策略只保存在本机并由本机页面修改。若另一个页面同时修改策略，这里会提示重新加载，不会静默覆盖。",
                "The policy is stored only on this machine and edited only on this machine's local page. If another page changes it at the same time, this page prompts you to reload instead of silently overwriting."
              )}
            </p>
          </>
        )}
      </section>

      {/* ── 4. Install token (4) ─────────────────────────────────────────────────────────── */}
      <section className="d-access-card" aria-labelledby="da-install-token" data-lf-access-section="install-token">
        <header className="d-access-card-head">
          <div className="d-access-title-group">
            <SectionIcon kind="key" />
            <div className="d-access-title-text">
              <h3 id="da-install-token">{tr("本机安装令牌", "Local install token")}</h3>
              <p className="d-access-desc">
                {tr("本机 AI 客户端使用的凭据；不是页面登录令牌。", "The credential local AI clients use; it is not a page sign-in token.")}
              </p>
            </div>
          </div>
        </header>
        {installPath === "" ? (
          <div className="d-install-missing" data-lf-token-missing="true">
            <p className="d-muted">
              {tr(
                "尚未生成安装令牌。页面不会伪造读取命令；请先完成本机登记，或使用现有的修复入口重新生成。",
                "No install token has been generated yet. This page will not invent a read command; register this machine first, or use the existing recovery entry to generate it again."
              )}
            </p>
            {props.joined && (
              <button type="button" className="d-mini" data-lf-token-recovery="true" onClick={props.onOpenRecovery}>
                {tr("恢复与管理员变更", "Recovery & admin changes")}
              </button>
            )}
          </div>
        ) : (
          <>
            <div className="d-kv">
              <span>{tr("令牌文件", "Token file")}</span>
              <code data-lf-token-file="true">{installPath}</code>
              <button
                type="button"
                className="d-mini"
                data-lf-copy="token-file"
                aria-label={tr("复制令牌文件路径", "Copy token file path")}
                onClick={() => void copy("token-file", installPath)}
              >
                {copyLabel("token-file", tr("复制路径", "Copy path"))}
              </button>
            </div>
            <div className="d-kv">
              <span>{tr("读取命令", "Read command")}</span>
              <code data-lf-token-command="true">{installCommand !== "" ? installCommand : "—"}</code>
              {installCommand !== "" && (
                <button
                  type="button"
                  className="d-mini"
                  data-lf-copy="token-command"
                  aria-label={tr("复制读取命令", "Copy read command")}
                  onClick={() => void copy("token-command", installCommand)}
                >
                  {copyLabel("token-command", tr("复制", "Copy"))}
                </button>
              )}
            </div>
            <div className="d-snippet-head">
              <span className="d-kv-label">{tr("安装示例", "Install example")}</span>
              <button
                type="button"
                className="d-mini"
                data-lf-copy="mcp-snippet"
                aria-label={tr("复制安装示例", "Copy install example")}
                onClick={() => void copy("mcp-snippet", mcpSnippet)}
              >
                {copyLabel("mcp-snippet", tr("复制", "Copy"))}
              </button>
            </div>
            <pre className="d-snippet" data-lf-access-snippet="true">{mcpSnippet}</pre>
            <p className="d-muted d-install-note">
              {tr(
                "把 <token> 换成令牌文件内容（读取命令的输出）；令牌只在本机保存，页面不要求登录，也不需要 Cookie。",
                "Replace <token> with the contents of the token file (the read command's output); the token stays on this machine, and the page requires no sign-in or cookie."
              )}
            </p>
          </>
        )}
      </section>

      {/* ── 5. Pending approvals + history (4) ───────────────────────────────────────────── */}
      <section className="d-access-card" aria-labelledby="da-approvals" data-lf-access-section="approvals">
        <header className="d-access-card-head">
          <div className="d-access-title-group">
            <SectionIcon kind="clock" />
            <div className="d-access-title-text">
              <h3 id="da-approvals">
                {tr("等待确认与历史", "Approvals & history")}
                {pendingCount > 0 ? (
                  <span className="tag amber" data-lf-access-pending-tag="true" data-lf-access-pending-tag-count={String(pendingCount)}>
                    {tr(`等待确认 ${pendingCount}`, `Awaiting approval ${pendingCount}`)}
                  </span>
                ) : (
                  <span hidden data-lf-access-pending-tag="true" data-lf-access-pending-tag-count="0" />
                )}
              </h3>
              <p className="d-access-desc">
                {tr("当前等待中的调用与最近处理过的记录。", "Calls awaiting approval now and recently handled records.")}
              </p>
              <p className="d-access-subdesc">
                {tr(
                  `本页没有逐次审批入口：需要确认的调用会立即失败（approval_unavailable）· AI 不能自行批准 · 停止或恢复 AI：${trayStopOrResume(tr)}`,
                  `This page has no per-call approval surface: a call that needs confirmation fails immediately (approval_unavailable). The AI cannot approve on its own. To stop or resume the AI: ${trayStopOrResume(tr)}.`
                )}
              </p>
            </div>
          </div>
        </header>
        {approvalsLoading && pending.length === 0 && (
          <p className="d-muted" role="status">
            {tr("正在读取等待确认与历史…", "Reading approvals and history…")}
          </p>
        )}
        {approvalsError !== null && (
          <div className="d-access-error" role="alert" data-lf-approvals-error="true">
            {errorSentence(approvalsError, tr)}
            <button type="button" className="d-mini" data-lf-approvals-retry="true" onClick={() => setApprovalsTick((value) => value + 1)}>
              {tr("重试", "Retry")}
            </button>
          </div>
        )}
        <div className="d-approval-list" data-lf-access-pending-list="true">
          {pending.length === 0 ? (
            <p className="d-muted" data-lf-access-pending-empty="true">
              {tr("当前没有等待确认的调用。", "No call is awaiting approval right now.")}
              {pendingCount > 0
                ? tr(`事件流报告等待确认 ${pendingCount} 个，正在同步列表。`, `The event stream reports ${pendingCount} awaiting approval; syncing the list.`)
                : ""}
            </p>
          ) : (
            pending.map((approval) => {
              const remaining = approval.expiresAtMs !== null ? Math.max(0, Math.ceil((approval.expiresAtMs - tick) / 1000)) : null;
              return (
                <div key={approval.approvalId} className="d-approval-row pending" data-lf-access-pending={approval.approvalId} data-lf-access-pending-tool={approval.tool}>
                  <div className="d-approval-main">
                    <div className="d-approval-title">
                      <span className="tag amber">{tr("等待确认", "Awaiting approval")}</span>
                      <code>{approval.tool}</code>
                      <span className="d-muted">
                        {approval.client !== null ? `${approval.client.name}${approval.client.version !== "" ? ` ${approval.client.version}` : ""}` : tr("未知客户端", "Unknown client")}
                        {approval.taskId !== null ? tr(` · 任务 ${approval.taskId}`, ` · Task ${approval.taskId}`) : ""}
                      </span>
                    </div>
                    <div className="d-approval-args">{approval.argsSummary || tr("（无可显示参数）", "(No arguments to display)")}</div>
                    <div className="d-muted">
                      {remaining !== null
                        ? tr(`预计 ${remaining}s 后过期`, `Expires in about ${remaining}s`)
                        : tr("无倒计时", "No countdown")}
                      {tr(
                        " · 2.2.14 的 AI 工作台不提供逐次确认入口；本页面连接声明 approval_ui=0，需要确认的调用会立即以 approval_unavailable 失败，不会等待或留下待确认项（旧版页面或 API 驱动的确认除外）。",
                        " · The 2.2.14 AI workbench offers no per-call confirmation; this page's connection declares approval_ui=0, so a call that asks fails immediately with approval_unavailable instead of waiting or leaving a pending item (legacy pages or API-driven decisions remain)."
                      )}
                    </div>
                  </div>
                </div>
              );
            })
          )}
        </div>
        <div className="d-history-list" data-lf-access-history="true">
          <div className="d-history-title">{tr("最近确认记录", "Recent decisions")}</div>
          {history.length === 0 ? (
            <p className="d-muted" data-lf-access-history-empty="true">
              {tr("最近没有处理记录。", "No recent decisions.")}
            </p>
          ) : (
            history.map((approval) => (
              <div key={approval.approvalId} className="d-history-row" data-lf-access-history-row={approval.approvalId} data-lf-access-history-state={approval.state}>
                <span className={"tag " + (approval.state === "allowed_once" ? "green" : approval.state === "denied" ? "red" : "")}>{approvalStateWord(approval.state, tr)}</span>
                <code>{approval.tool}</code>
                <span className="d-history-args">{approval.argsSummary || "—"}</span>
                <span className="d-muted">{approval.decidedAtMs !== null ? formatMoment(approval.decidedAtMs) : "—"}</span>
              </div>
            ))
          )}
        </div>
        <p className="d-muted d-approval-note" data-lf-access-approval-note="true">
          {tr(
            "决策只发生在本机页面（回环 + 同源）；AI 的 MCP 通道没有确认路由，也拿不到 approval_id。策略与确认记录写入本机审计；想查看跨机器的调用记录，请前往",
            "Decisions happen only on this machine's local page (loopback + same-origin); AI's MCP channel has no confirmation route and never receives approval_id. Policies and confirmation records are written to this machine's audit log; to view call records across machines, go to"
          )}{" "}
          <button type="button" className="d-link" data-lf-access-open-activity="true" onClick={props.onOpenActivity}>
            {tr("群组 Activity", "Group Activity")}
          </button>
          {tr("。", ".")}
        </p>
      </section>

      {/* ── 6. Group tokens (8, last; mobile last) ───────────────────────────────────────── */}
      <section className="d-access-card" aria-labelledby="da-tokens" data-lf-access-section="tokens">
        <header className="d-access-card-head">
          <div className="d-access-title-group">
            <SectionIcon kind="users" />
            <div className="d-access-title-text">
              <h3 id="da-tokens">{tr("群组令牌", "Group tokens")}</h3>
              <p className="d-access-desc">
                {tr(
                  "管理员可签发显式范围的群组令牌；仅显示一次。",
                  "Admins can issue group tokens with an explicit machine scope; each token is shown only once."
                )}
              </p>
              <p className="d-access-subdesc">
                {props.joined
                  ? tr("群组 AI 客户端通过 /mcp/all 使用；仅管理员可签发与撤销。", "Group AI clients use these through /mcp/all; only admins can issue and revoke them.")
                  : tr("当前仅本机使用，没有群组令牌。", "Currently local only; there are no group tokens.")}
              </p>
            </div>
          </div>
          {isAdmin && (
            <div className="d-access-head-actions">
              <button
                type="button"
                className="d-mini"
                data-lf-token-mint-open="true"
                aria-controls="da-token-mint"
                onClick={() => {
                  const node = document.getElementById("da-token-mint-name");
                  node?.scrollIntoView?.({ block: "center" });
                  node?.focus();
                }}
              >
                {tr("+ 签发", "+ Issue")}
              </button>
            </div>
          )}
        </header>

        {!props.joined && (
          <p className="d-muted" data-lf-access-tokens-local="true">
            {tr(
              "当前仅本机使用，没有群组令牌。加入群组后，管理员可在此为 AI 客户端签发带显式机器范围的群组令牌。",
              "Currently local only; there are no group tokens. After you join a group, admins can issue group tokens with an explicit machine scope for AI clients here."
            )}
          </p>
        )}

        {props.joined && !isAdmin && (
          <div className="d-access-gate" data-lf-access-admin-gate="member">
            <b>{tr("令牌管理仅群组管理员可见。", "Token management is visible only to group admins.")}</b>{" "}
            {tr(
              "成员页面不读取令牌列表；需要签发或撤销群组令牌时，请由管理员在本机页面操作。",
              "Member pages do not read the token list; to issue or revoke group tokens, ask an admin to do it on their local page."
            )}
          </div>
        )}

        {isAdmin && (
          <>
            {tokensError !== null && (
              <div className="d-access-error" role="alert" data-lf-tokens-error="true">
                {errorSentence(tokensError, tr)}
                <button type="button" className="d-mini" data-lf-tokens-retry="true" onClick={() => setTokensTick((value) => value + 1)}>
                  {tr("重试", "Retry")}
                </button>
              </div>
            )}
            {tokenNotice !== null && (
              <div className="d-access-note" role="status" data-lf-token-notice="true">
                {tokenNotice.kind === "epoch_bumped"
                  ? tr(
                      "令牌世代已推进：所有现有群组令牌失效，需要按新的世代重新签发。",
                      "Token epoch advanced: all existing group tokens are now invalid; issue new tokens under the new epoch."
                    )
                  : tokenNotice.already
                    ? tr("该令牌此前已撤销，已从列表移除。", "This token was already revoked and has been removed from the list.")
                    : tokenNotice.pendingSync
                      ? tr("撤销待同步：其他机器同步后生效。", "Revocation pending sync: it takes effect after other machines sync.")
                      : tr("令牌已撤销；使用它的 AI 客户端立即失效。", "Token revoked; AI clients using it stop working immediately.")}
              </div>
            )}
            {tokenError !== null && (
              <div className="d-access-error" role="alert" data-lf-token-error="true">
                {errorSentence(tokenError, tr)}
              </div>
            )}
            {createdToken !== null && (
              <div className="d-token-reveal" data-lf-token-reveal="true">
                <div>
                  <b>{tr(`令牌 “${createdToken.name}” 已签发，只显示这一次。`, `Token "${createdToken.name}" issued; it is shown only this once.`)}</b>
                  <p className="d-muted">
                    {createdToken.pendingSync
                      ? tr("该令牌待同步到其他机器；同步后生效。", "This token is pending sync to other machines; it takes effect after sync.")
                      : tr("请立即复制并交给 AI 客户端；关闭后无法再次查看。", "Copy it now and give it to the AI client; it cannot be viewed again after closing.")}
                  </p>
                </div>
                <div className="d-access-row">
                  <code data-lf-token-value="true">{createdToken.token !== "" ? createdToken.token : tr("（后端未返回明文令牌）", "(Backend did not return a plaintext token)")}</code>
                  {createdToken.token !== "" && (
                    <button
                      type="button"
                      className="d-mini"
                      data-lf-token-copy="true"
                      data-lf-copy="created-token"
                      aria-label={tr("复制新令牌", "Copy new token")}
                      onClick={() => void copy("created-token", createdToken.token)}
                    >
                      {copyLabel("created-token", tr("复制令牌", "Copy token"))}
                    </button>
                  )}
                  <button type="button" className="d-mini" data-lf-token-reveal-close="true" onClick={() => setCreatedToken(null)}>
                    {tr("我已保存", "I've saved it")}
                  </button>
                </div>
              </div>
            )}

            <div className="d-token-form" data-lf-token-mint="true" id="da-token-mint">
              <div className="d-policy-block-head">
                <b>{tr("签发群组令牌", "Issue group token")}</b>
                <span className="d-muted">{tr("必须显式选择至少一台机器；不提供“全部机器”范围", 'You must explicitly select at least one machine; there is no "all machines" scope')}</span>
              </div>
              <div className="d-token-fields">
                <label>
                  <span>{tr("令牌名称", "Token name")}</span>
                  <input
                    type="text"
                    id="da-token-mint-name"
                    value={mintName}
                    maxLength={64}
                    placeholder={tr("例如 laptop-agent", "e.g. laptop-agent")}
                    data-lf-token-name="true"
                    onChange={(event) => setMintName(event.target.value)}
                  />
                </label>
                <label>
                  <span>{tr("有效期", "Expiry")}</span>
                  <select value={mintExpiry} data-lf-token-expiry="true" onChange={(event) => setMintExpiry(event.target.value)}>
                    {expiryOptions.map((option) => (
                      <option key={option.value} value={option.value}>
                        {option.label}
                      </option>
                    ))}
                  </select>
                </label>
              </div>
              <fieldset className="d-token-devices">
                <legend>{tr("可到达的机器（显式范围）", "Reachable machines (explicit scope)")}</legend>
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
                      {member.isSelf ? <em>{tr("本机", "This machine")}</em> : null}
                    </span>
                  </label>
                ))}
              </fieldset>
              <label className="d-check d-token-destructive" data-lf-token-allow-destructive="true">
                <input type="checkbox" checked={mintDestructive} onChange={(event) => setMintDestructive(event.target.checked)} />
                <span>
                  <b>{tr("允许破坏性操作", "Allow destructive operations")}</b>
                  <em>{tr("勾选后令牌可执行破坏性工具；否则敏感调用按目标机器确认策略询问", "When checked, the token can run destructive tools; otherwise sensitive calls follow the target machine's confirmation policy")}</em>
                </span>
              </label>
              <p className="d-token-scope-note" data-lf-token-scope-note="true">
                {tr(
                  `新令牌使用当前默认工具范围（${defaultToolCount} 个 AI 工具，不含内部 txn/cast 工具）。已签发的令牌是签发时的范围快照，升级后新增的工具（如 task.*）不会自动加入，需要重新签发；旧令牌在替换客户端配置后再撤销。`,
                  `New tokens get the current default tool scope (${defaultToolCount} AI tools; no internal txn/cast tools). An issued token's scope is a snapshot: tools added by later releases (such as task.*) are not added automatically — re-issue the token, update the client, then revoke the old one.`
                )}
              </p>
              <div className="d-access-row">
                <button type="button" className="d-btn primary" data-lf-token-mint-submit="true" disabled={minting} onClick={() => void submitMint()}>
                  {minting ? tr("正在签发…", "Issuing…") : tr("签发令牌", "Issue token")}
                </button>
                <span className="d-muted">{tr("破坏性操作默认不勾选；令牌与操作写入群组审计，最近使用时间不逐令牌记录（见 Activity）。", "Destructive operations are off by default; tokens and operations are written to the group audit log, and last-used time is not tracked per token (see Activity).")}</span>
              </div>
            </div>

            <div className="d-token-list" data-lf-token-list="true">
              <div className="d-history-title">
                {tr(
                  `现有群组令牌 ${tokensLoading ? "· 正在读取…" : tokens !== null ? `· ${tokenRows.length} 个` : ""}`,
                  `Existing group tokens ${
                    tokensLoading ? "· Reading…" : tokens !== null ? `· ${tokenRows.length} token${tokenRows.length === 1 ? "" : "s"}` : ""
                  }`
                )}
              </div>
              {tokens !== null && tokenRows.length === 0 && !tokensLoading && (
                <p className="d-muted" data-lf-token-empty="true">
                  {tr("还没有群组令牌。签发后 AI 客户端可凭它访问所选机器上的 /mcp/all。", "No group tokens yet. After you issue one, AI clients can use it to reach /mcp/all on the selected machines.")}
                </p>
              )}
              {tokenRows.map((token) => {
                const expired = token.expiresMs !== null && token.expiresMs <= tick;
                const missingShown = token.missingTools.slice(0, 8);
                const extraShown = token.extraTools.slice(0, 8);
                const scopeStaleActive = token.scopeStale && !token.revoked && !expired;
                return (
                  <div key={token.id} className="d-token-row" data-lf-token-row={token.id} data-lf-token-state={token.revoked ? "revoked" : expired ? "expired" : "active"}>
                    <div className="d-token-main">
                      <div className="d-token-title">
                        <b data-lf-token-row-name="true">{token.name}</b>
                        <span className={"tag " + (token.revoked ? "red" : expired ? "amber" : "green")}>
                          {token.revoked ? tr("已撤销", "Revoked") : expired ? tr("已过期", "Expired") : tr("有效", "Active")}
                        </span>
                        <span className="d-muted">id {token.id.slice(0, 12)}</span>
                      </div>
                      <div className="d-token-meta">
                        <span>
                          {tr("范围：", "Scope: ")}
                          {token.deviceIds.length > 0 ? token.deviceIds.map((id) => memberNames.get(id) ?? id.slice(0, 10)).join(tr("、", ", ")) : "—"}
                        </span>
                        <span>
                          {tr("破坏性操作：", "Destructive operations: ")}
                          {token.allowDestructive === true ? tr("允许", "Allowed") : tr("不允许（按确认策略）", "Not allowed (follows confirmation policy)")}
                        </span>
                        <span>
                          {tr("有效期：", "Expires: ")}
                          {token.expiresMs !== null ? formatMoment(token.expiresMs) : tr("永久", "Never")}
                        </span>
                        <span data-lf-token-scope="true" data-lf-token-scope-stale={scopeStaleActive ? "true" : "false"}>
                          {tr("工具范围：", "Tool scope: ")}
                          {token.toolCount}
                          {tokens !== null && tokens.defaultToolCount !== null ? ` / ${tokens.defaultToolCount}` : ""}
                          {tr(" 个", "")}
                          {scopeStaleActive
                            ? tr("（与当前默认范围不同）", " (differs from the current default)")
                            : ""}
                        </span>
                        <span>
                          {tr("最近使用：不逐令牌记录；可在 Activity 按令牌名搜索", "Last used: not tracked per token; search Activity by token name")}
                        </span>
                      </div>
                      {scopeStaleActive && (
                        <p className="d-token-warning" role="status" data-lf-token-scope-warning={token.id}>
                          {tr(
                            `此令牌的签发范围与当前默认范围不同：缺少 ${token.missingTools.length} 个工具${missingShown.length > 0 ? `（${missingShown.join("、")}${token.missingTools.length > missingShown.length ? "…" : ""}）` : ""}；多出 ${token.extraTools.length} 个内部或已移除工具${extraShown.length > 0 ? `（${extraShown.join("、")}${token.extraTools.length > extraShown.length ? "…" : ""}）` : ""}。需要 task.* 或新工具时，请重新签发令牌、更新客户端配置，再撤销此令牌。`,
                            `This token's scope differs from the current default: ${token.missingTools.length} missing tool(s)${missingShown.length > 0 ? ` (${missingShown.join(", ")}${token.missingTools.length > missingShown.length ? "…" : ""})` : ""} and ${token.extraTools.length} internal or removed tool(s)${extraShown.length > 0 ? ` (${extraShown.join(", ")}${token.extraTools.length > extraShown.length ? "…" : ""})` : ""}. Re-issue the token and update the client before using task.* or another newer tool, then revoke this one.`
                          )}
                        </p>
                      )}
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
                            {revoking === token.id ? tr("正在撤销…", "Revoking…") : tr("确认撤销", "Confirm revoke")}
                          </button>
                          <button type="button" className="d-mini" onClick={() => setConfirmRevoke(null)}>
                            {tr("取消", "Cancel")}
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
                          {tr("撤销", "Revoke")}
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>

            <div className="d-token-rotate" data-lf-token-rotate-box="true">
              <div>
                <b>{tr("轮换全部群组令牌", "Rotate all group tokens")}</b>
                <p className="d-muted">
                  {tr(
                    "推进令牌世代会使所有现有群组令牌立即失效（含已签发未过期的）；之后需要重新签发。当前世代：",
                    "Advancing the token epoch invalidates all existing group tokens immediately (including unexpired ones); you will need to issue new ones. Current epoch: "
                  )}
                  <code data-lf-token-epoch="true">{props.status?.tokenEpoch ?? "—"}</code>
                </p>
              </div>
              {confirmRotate ? (
                <div className="d-access-row">
                  <button type="button" className="d-btn danger" data-lf-token-rotate-confirm="true" disabled={rotating} onClick={() => void rotateTokens()}>
                    {rotating ? tr("正在轮换…", "Rotating…") : tr("确认轮换", "Confirm rotation")}
                  </button>
                  <button type="button" className="d-mini" onClick={() => setConfirmRotate(false)}>
                    {tr("取消", "Cancel")}
                  </button>
                </div>
              ) : (
                <button type="button" className="d-btn" data-lf-token-rotate="true" onClick={() => setConfirmRotate(true)}>
                  {tr("轮换全部令牌", "Rotate all tokens")}
                </button>
              )}
            </div>
          </>
        )}

        {props.joined && (
          <div className="d-access-row d-access-foot">
            <button type="button" className="d-mini" data-lf-access-open-group="true" onClick={props.onOpenGroupPanel}>
              {tr("打开群组面板", "Open group panel")}
            </button>
            <button type="button" className="d-mini" data-lf-access-open-recovery="true" onClick={props.onOpenRecovery}>
              {tr("恢复与管理员变更", "Recovery & admin changes")}
            </button>
            <span className="d-muted">{tr("管理员变更需要共同签署；恢复由离线锚点密钥签署。", "Admin changes require joint signatures; recovery is signed with the offline Anchor key.")}</span>
          </div>
        )}
      </section>
    </div>
  );
}

function LockGlyph() {
  return (
    <svg className="d-access-lock" viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
      <rect x="5" y="10.5" width="14" height="9.5" rx="2.2" />
      <path d="M8.2 10.5V8a3.8 3.8 0 0 1 7.6 0v2.5" strokeLinecap="round" />
    </svg>
  );
}

function SectionIcon(props: { kind: "link" | "spark" | "shield" | "key" | "clock" | "users" }) {
  const path = (() => {
    switch (props.kind) {
      case "link":
        return <path d="M10 13.7a4 4 0 0 0 5.7 0l2.8-2.8a4 4 0 0 0-5.7-5.7L11.6 6.4M14 10.3a4 4 0 0 0-5.7 0L5.5 13.1a4 4 0 0 0 5.7 5.7l1.2-1.2" strokeLinecap="round" />;
      case "spark":
        return <path d="M12 3.5l1.9 5.1 5.1 1.9-5.1 1.9L12 17.5l-1.9-5.1L5 10.5l5.1-1.9L12 3.5zM18.5 16l.8 2 2 .8-2 .8-.8 2-.8-2-2-.8 2-.8.8-2z" strokeLinejoin="round" />;
      case "shield":
        return <path d="M12 3.5l7 2.8v5.4c0 4-2.8 7.2-7 8.8-4.2-1.6-7-4.8-7-8.8V6.3l7-2.8zM9 11.8l2.1 2.1L15.2 9.7" strokeLinecap="round" strokeLinejoin="round" />;
      case "key":
        return <path d="M14.8 8.6a4.2 4.2 0 1 1-3.1 3.4L4.5 19.2v2.1h2.2l1.1-1.1v-1.6h1.6l1.4-1.4M15.7 8.9h.01" strokeLinecap="round" strokeLinejoin="round" />;
      case "clock":
        return <path d="M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM12 7.2v5l3.2 1.9" strokeLinecap="round" strokeLinejoin="round" />;
      case "users":
        return <path d="M9.2 11.2a3.4 3.4 0 1 0 0-6.8 3.4 3.4 0 0 0 0 6.8zM3.4 19.5c0-3 2.6-5.2 5.8-5.2s5.8 2.2 5.8 5.2M16.5 11.2a3 3 0 1 0 0-6M17.4 14.5c2 .5 3.4 2.2 3.4 4.4" strokeLinecap="round" strokeLinejoin="round" />;
      default:
        return null;
    }
  })();
  return (
    <span className={"d-access-sec-ico is-" + props.kind} aria-hidden="true">
      <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" strokeWidth="1.8">
        {path}
      </svg>
    </span>
  );
}

export default DAccess;
