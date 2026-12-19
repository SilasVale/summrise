/**
 * Fleet pages in the Option D Chinese voice (Overview / Machines / Activity). Access lives in
 * `DAccess.tsx`. These replace the legacy English Fleet components in the D shell: white ground,
 * ink functional, orange only for confirmation/brand, Inter + Noto SC, D radius and spacing.
 *
 * Reads stay bounded and explicit: Overview/Machines render the canonical status + one fleet read;
 * Activity reads the group audit once when opened (and on Retry), never polls. A failed read is a
 * named Chinese error with Retry, never an endless skeleton.
 */
import { useCallback, useEffect, useMemo, useState } from "react";
import type { FetchLike, HostlessRead } from "../localApi";
import { promoteMember, readHostlessAudit, removeMachine } from "../localApi";
import type {
  GroupView,
  HostlessAudit,
  HostlessAuditRow,
  HostlessFleet,
  HostlessStatus
} from "./localGroupModel";
import { formatMoment } from "./LocalGroupShared";
import {
  D_PRESENCE,
  D_ROLE,
  dAnchorLine,
  dDeviceName,
  dFailureText,
  dGroupPhaseLabel,
  dMachineRows,
  dSyncLine,
  type DMachineRow
} from "./dGroupCopy";

export type DFleetCommonProps = {
  status: HostlessStatus | null;
  view: GroupView;
  thisId: string | null;
  thisName: string;
  fleetRead: HostlessRead<HostlessFleet> | null;
  fetchFn: FetchLike;
  onRetryFleet: () => void;
  onOpenMachine: (id: string) => void;
  onOpenAddMachine: () => void;
  onOpenProposals: () => void;
  onOpenRecovery: () => void;
  onOpenGroupPanel: () => void;
  onOpenActivity: () => void;
  onOpenAccess: () => void;
  onChanged: () => void | Promise<void>;
};

function FleetLoading() {
  return <p className="d-muted" role="status">正在读取群组状态…</p>;
}

function FleetReadError(props: { message: string; onRetry: () => void }) {
  return (
    <div className="d-fleet-error" role="alert" data-lf-fleet-error="true">
      <b>群组读取失败：</b>
      {props.message}
      <button type="button" className="d-mini" data-lf-fleet-retry="true" onClick={props.onRetry}>
        重试
      </button>
    </div>
  );
}

function roleWord(role: string): string {
  return D_ROLE[role] ?? role;
}

function PresenceTag({ presence }: { presence: string }) {
  const label = D_PRESENCE[presence] ?? presence;
  const tone = presence === "online" ? "green" : presence === "offline" ? "amber" : "";
  return (
    <span className={"d-tag " + tone} data-lf-presence={presence}>
      {label}
    </span>
  );
}

function MachineFacts(props: { row: DMachineRow; thisId: string | null }) {
  const { row } = props;
  return (
    <>
      <b>{row.name}</b>
      {row.isSelf && <span className="d-tag ink">本机</span>}
      <span className="d-tag">{roleWord(row.role)}</span>
      <PresenceTag presence={row.presence} />
      {row.version !== null && <span className="d-muted">v{row.version}</span>}
    </>
  );
}

// ── Overview ─────────────────────────────────────────────────────────────────────────────────
export function DFleetOverview(props: DFleetCommonProps) {
  const { status, view } = props;
  if (status === null) return <FleetLoading />;
  const groupName = status.group?.name ?? "group";
  const fleet = props.fleetRead !== null && props.fleetRead.kind === "ok" ? props.fleetRead.value : null;
  const rows = dMachineRows(status, fleet);
  const pendingCount = status.sync.pendingProposals + status.pendingAcceptance.length;
  const recoveryNeeded = view.recoveryNeeded || status.recovery.needed;
  const conflict = view.adminConflict ?? status.sync.adminConflict ?? null;
  const error = props.fleetRead !== null && props.fleetRead.kind !== "ok" ? dFailureText(props.fleetRead) : null;
  return (
    <div className="d-fleet" data-lf-fleet-overview="true">
      {error !== null && <FleetReadError message={error} onRetry={props.onRetryFleet} />}
      {(conflict !== null || recoveryNeeded || pendingCount > 0) && (
        <div className="d-fleet-notices">
          {conflict !== null && (
            <div className="d-fleet-warn" role="alert" data-lf-overview-conflict="true">
              <b>管理员变更冲突：</b>两项有效变更互相冲突，群组保持上一状态；只有锚点签名的恢复可以解除。
              <button type="button" className="d-mini" data-lf-overview-recovery="true" onClick={props.onOpenRecovery}>
                打开恢复
              </button>
            </div>
          )}
          {conflict === null && recoveryNeeded && (
            <div className="d-fleet-warn" role="alert" data-lf-overview-recovery-needed="true">
              <b>群组需要恢复：</b>请使用离线锚点密钥签署恢复，或在群组面板中查看恢复状态。
              <button type="button" className="d-mini" data-lf-overview-recovery="true" onClick={props.onOpenRecovery}>
                打开恢复
              </button>
            </div>
          )}
          {pendingCount > 0 && (
            <div className="d-fleet-note" role="status" data-lf-overview-pending="true">
              <b>待处理变更：</b>
              {status.sync.pendingProposals} 项提案等待共同签署，{status.pendingAcceptance.length} 项等待这台机器接受。
              <button type="button" className="d-mini" data-lf-overview-proposals="true" onClick={props.onOpenProposals}>
                查看待处理变更
              </button>
            </div>
          )}
        </div>
      )}

      <div className="d-fleet-grid">
        <section className="d-access-card" aria-labelledby="df-overview-group">
          <header className="d-access-card-head">
            <h3 id="df-overview-group">群组</h3>
            <span className="d-tag">{dGroupPhaseLabel(view)}</span>
          </header>
          <dl className="d-facts">
            <div>
              <dt>群组名称</dt>
              <dd data-lf-group-name="true">{groupName}</dd>
            </div>
            <div>
              <dt>群组 ID</dt>
              <dd>
                <code data-lf-group-id="true">{status.group?.id ?? "—"}</code>
              </dd>
            </div>
            <div>
              <dt>本机角色</dt>
              <dd data-lf-overview-role="true">{roleWord(status.role)}</dd>
            </div>
            <div>
              <dt>成员</dt>
              <dd>
                {status.members.length} 台 · 管理员 {status.admins.length} 位
              </dd>
            </div>
            <div>
              <dt>同步</dt>
              <dd data-lf-overview-sync="true">{dSyncLine(status)}</dd>
            </div>
            <div>
              <dt>令牌世代</dt>
              <dd>
                <code data-lf-overview-token-epoch="true">{status.tokenEpoch ?? "—"}</code>
              </dd>
            </div>
            <div>
              <dt>恢复锚点</dt>
              <dd data-lf-anchor-state="true">{dAnchorLine(status)}</dd>
            </div>
            <div>
              <dt>恢复状态</dt>
              <dd data-lf-overview-recovery-state="true">{recoveryNeeded ? "需要恢复" : "正常"}</dd>
            </div>
          </dl>
          <div className="d-access-row d-fleet-actions">
            <button type="button" className="d-btn primary" data-lf-overview-add="true" onClick={props.onOpenAddMachine}>
              邀请机器
            </button>
            <button type="button" className="d-btn" data-lf-overview-machines="true" onClick={() => props.onOpenMachine("")}>
              查看全部机器
            </button>
            <button type="button" className="d-mini" data-lf-overview-proposals-entry="true" onClick={props.onOpenProposals}>
              待处理变更
            </button>
            <button type="button" className="d-mini" data-lf-overview-recovery-entry="true" onClick={props.onOpenRecovery}>
              恢复
            </button>
            <button type="button" className="d-mini" data-lf-overview-group-panel="true" onClick={props.onOpenGroupPanel}>
              打开群组面板
            </button>
          </div>
        </section>

        <section className="d-access-card" aria-labelledby="df-overview-machines">
          <header className="d-access-card-head">
            <h3 id="df-overview-machines">机器</h3>
            <span className="d-muted">
              {fleet !== null ? `${fleet.peerOnline}/${fleet.total} 在线（本机观测）` : "等待 Fleet 读取"}
            </span>
          </header>
          <div className="d-fleet-machine-list" data-lf-overview-machines-list="true">
            {rows.length === 0 && <p className="d-muted">还没有机器。邀请一台机器加入群组。</p>}
            {rows.map((row) => (
              <div key={row.id} className="d-fleet-machine-row" data-lf-overview-machine={row.id}>
                <div className="d-fleet-machine-main">
                  <MachineFacts row={row} thisId={props.thisId} />
                  <span className="d-muted d-fleet-id">{row.id}</span>
                </div>
                <button type="button" className="d-mini" data-lf-overview-open-machine={row.id} onClick={() => props.onOpenMachine(row.id)}>
                  {row.isSelf ? "打开本机" : "查看机器"}
                </button>
              </div>
            ))}
          </div>
          {fleet !== null && fleet.unreachable.length > 0 && (
            <p className="d-muted" data-lf-overview-unreachable="true">
              不可达：{fleet.unreachable.map((entry) => `${entry.name}${entry.error !== null ? `（${entry.error}）` : ""}`).join("、")}。其余机器可能仍有更多新状态。
            </p>
          )}
          <div className="d-access-row d-fleet-actions">
            <button type="button" className="d-mini" data-lf-overview-open-activity="true" onClick={props.onOpenActivity}>
              查看群组 Activity
            </button>
            <button type="button" className="d-mini" data-lf-overview-open-access="true" onClick={props.onOpenAccess}>
              查看接入与策略
            </button>
          </div>
        </section>
      </div>
    </div>
  );
}

// ── Machines ─────────────────────────────────────────────────────────────────────────────────
export function DFleetMachines(props: DFleetCommonProps) {
  const { status } = props;
  const [busyId, setBusyId] = useState<string | null>(null);
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  if (status === null) return <FleetLoading />;
  const fleet = props.fleetRead !== null && props.fleetRead.kind === "ok" ? props.fleetRead.value : null;
  const rows = dMachineRows(status, fleet);
  const isAdmin = status.role === "admin";
  const readError = props.fleetRead !== null && props.fleetRead.kind !== "ok" ? dFailureText(props.fleetRead) : null;
  const fleetNote = fleet === null ? "Fleet 读取未完成，下面只显示本机规范成员表；在线状态可能不完整。" : `在线状态来自本机观测：${fleet.peerOnline}/${fleet.total} 台其他机器可达。`;
  const doPromote = async (row: DMachineRow) => {
    if (busyId !== null) return;
    setBusyId(row.id);
    setNotice(null);
    setError(null);
    const result = await promoteMember(row.id, { pair: false }, props.fetchFn);
    setBusyId(null);
    if (result.kind === "ok") {
      setNotice(`已为 ${row.name} 发起管理员提升：目标机器需接受，其他管理员需共同签署；生效前本机仍按当前角色显示。`);
      void props.onChanged();
      return;
    }
    setError(dFailureText(result));
  };
  const doRemove = async (row: DMachineRow) => {
    if (busyId !== null || row.isSelf) return;
    setBusyId(row.id);
    setConfirmRemove(null);
    setNotice(null);
    setError(null);
    const result = await removeMachine(row.id, props.fetchFn);
    setBusyId(null);
    if (result.kind === "ok") {
      const body = result.value !== null && typeof result.value === "object" ? (result.value as { applied?: unknown; state?: unknown; kind?: unknown }) : null;
      const isAdminRemoval = body?.kind === "admin" || row.role === "admin";
      const applied = body?.applied === true || body?.state === "applied" || body?.state === "published";
      setNotice(
        isAdminRemoval && !applied
          ? `已发起移除管理员 ${row.name}：等待其他管理员共同签署；生效时令牌世代会推进，现有舰队令牌需重新签发。`
          : `已移除 ${row.name}：本机数据保留，重新加入需要管理员的新邀请${isAdminRemoval ? "；令牌世代将推进，现有舰队令牌需重新签发" : ""}。`
      );
      void props.onChanged();
      return;
    }
    setError(dFailureText(result));
  };
  return (
    <div className="d-fleet" data-lf-fleet-machines="true">
      {readError !== null && <FleetReadError message={readError} onRetry={props.onRetryFleet} />}
      {error !== null && (
        <div className="d-access-error" role="alert" data-lf-machines-error="true">
          {error}
        </div>
      )}
      {notice !== null && (
        <div className="d-access-note" role="status" data-lf-machines-notice="true">
          {notice}
        </div>
      )}
      <section className="d-access-card" aria-labelledby="df-machines-title">
        <header className="d-access-card-head">
          <h3 id="df-machines-title">群组机器</h3>
          <span className="d-muted">{fleetNote}</span>
        </header>
        {!isAdmin && (
          <div className="d-access-gate" data-lf-gated-note="true">
            只有管理员可以提升或移除成员；成员可以查看机器并打开远程只读观察。需要管理员操作时，请联系管理员在本机页面处理。
          </div>
        )}
        <div className="d-fleet-machine-list" data-lf-machines-list="true">
          {rows.map((row) => (
            <div key={row.id} className="d-fleet-machine-row" data-lf-machine-row={row.id} data-lf-machine-role={row.role}>
              <div className="d-fleet-machine-main">
                <MachineFacts row={row} thisId={props.thisId} />
                <span className="d-muted d-fleet-id">{row.id}</span>
              </div>
              <div className="d-token-actions">
                <button type="button" className="d-mini" data-lf-machine-open={row.id} onClick={() => props.onOpenMachine(row.id)}>
                  {row.isSelf ? "打开本机" : "只读观察"}
                </button>
                {isAdmin && !row.isSelf && row.role !== "admin" && (
                  <button type="button" className="d-mini" data-lf-machine-promote={row.id} disabled={busyId !== null} onClick={() => void doPromote(row)}>
                    {busyId === row.id ? "提交中…" : "提升为管理员"}
                  </button>
                )}
                {isAdmin && !row.isSelf && (confirmRemove === row.id ? (
                  <>
                    <button type="button" className="d-btn danger" data-lf-machine-confirm-remove={row.id} disabled={busyId !== null} onClick={() => void doRemove(row)}>
                      {busyId === row.id ? "移除中…" : "确认移除"}
                    </button>
                    <button type="button" className="d-mini" onClick={() => setConfirmRemove(null)}>
                      取消
                    </button>
                  </>
                ) : (
                  <button type="button" className="d-mini" data-lf-machine-remove={row.id} disabled={busyId !== null} onClick={() => setConfirmRemove(row.id)}>
                    移除
                  </button>
                ))}
              </div>
            </div>
          ))}
        </div>
        <div className="d-access-row d-fleet-actions">
          <button type="button" className="d-btn primary" data-lf-machines-add="true" onClick={props.onOpenAddMachine}>
            邀请机器
          </button>
          <button type="button" className="d-mini" data-lf-machines-proposals="true" onClick={props.onOpenProposals}>
            待处理变更 {status.sync.pendingProposals + status.pendingAcceptance.length}
          </button>
          <button type="button" className="d-mini" data-lf-machines-recovery="true" onClick={props.onOpenRecovery}>
            恢复
          </button>
          <button type="button" className="d-mini" data-lf-machines-group-panel="true" onClick={props.onOpenGroupPanel}>
            打开群组面板
          </button>
        </div>
      </section>
    </div>
  );
}

// ── Activity ─────────────────────────────────────────────────────────────────────────────────
function dRowAction(row: HostlessAuditRow): string {
  if (row.tool !== "") return row.tool;
  if (row.kind !== "") return row.kind;
  return "活动";
}

function dRowOutcome(row: HostlessAuditRow): string {
  if (row.refusalKind !== null && row.refusalKind !== undefined && row.refusalKind !== "") return `拒绝 · ${row.refusalKind}`;
  if (row.outcome === "ok" || row.outcome === "allowed" || row.outcome === "allow") return "成功";
  if (row.outcome === "denied" || row.outcome === "refused" || row.outcome === "deny") return "已拒绝";
  if (row.outcome === "ask") return "等待确认";
  if (row.outcome === "error" || row.outcome === "failed") return "失败";
  return row.outcome !== "" ? row.outcome : "—";
}

function dCredential(row: HostlessAuditRow): string {
  if (row.credentialKind !== null && row.credentialKind !== "") {
    const kind = row.credentialKind === "install_token" ? "安装令牌" : row.credentialKind === "fleet_token" ? "舰队令牌" : row.credentialKind;
    const id = row.credentialId !== "" ? row.credentialId : row.tokenId;
    return `${kind}${id !== "" ? ` ${id.slice(0, 12)}` : ""}`;
  }
  if (row.caller !== "") return row.caller;
  return "本机页面";
}

function AuditRow({ row, status }: { row: HostlessAuditRow; status: HostlessStatus | null }) {
  return (
    <div className="d-audit-row" data-lf-activity-row="true" data-lf-audit-tool={row.tool} data-lf-audit-outcome={row.outcome}>
      <span className="d-audit-time" data-lf-audit-time="true">{row.tsMs !== null ? formatMoment(row.tsMs) : "—"}</span>
      <span className="d-audit-machine">{dDeviceName(status, row.deviceId)}</span>
      <span className="d-audit-action">
        <code>{dRowAction(row)}</code>
        {row.status !== null && <span className="d-muted"> · HTTP {row.status}</span>}
        {row.durationMs !== null && <span className="d-muted"> · {row.durationMs}ms</span>}
        {row.epoch !== null && row.epoch !== undefined && <span className="d-muted"> · 世代 {row.epoch}</span>}
      </span>
      <span className="d-audit-credential">{dCredential(row)}</span>
      <span className="d-tag">{dRowOutcome(row)}</span>
    </div>
  );
}

export function DFleetActivity(props: DFleetCommonProps) {
  const { status, view } = props;
  const [read, setRead] = useState<HostlessRead<HostlessAudit> | null>(null);
  const [tick, setTick] = useState(0);
  const [loading, setLoading] = useState(false);
  const fetchFn = props.fetchFn;
  useEffect(() => {
    if (!view.canReadFleet) return;
    let live = true;
    setLoading(true);
    void readHostlessAudit(200, fetchFn).then((result) => {
      if (!live) return;
      setLoading(false);
      setRead(result);
    });
    return () => {
      live = false;
    };
  }, [fetchFn, tick, view.canReadFleet]);
  const retry = useCallback(() => setTick((value) => value + 1), []);
  const audit = read !== null && read.kind === "ok" ? read.value : null;
  const rows = useMemo(() => (audit !== null ? [...audit.lines].sort((left, right) => (right.tsMs ?? 0) - (left.tsMs ?? 0)) : []), [audit]);
  const error = read !== null && read.kind !== "ok" ? dFailureText(read) : null;
  return (
    <div className="d-fleet" data-lf-fleet-activity="true">
      <section className="d-access-card" aria-labelledby="df-activity-title">
        <header className="d-access-card-head">
          <h3 id="df-activity-title">群组 Activity</h3>
          <span className="d-muted">
            {audit !== null
              ? `来自可达机器 · 返回 ${audit.lines.length} 条${audit.partial ? "（部分机器未应答，记录不完整）" : ""}`
              : loading
                ? "正在读取群组活动…"
                : "按需读取"}
          </span>
        </header>
        <p className="d-muted d-activity-note" data-lf-activity-note="true">
          活动来自当前可达的机器，不保证是完整记录；仅本机历史留在本机。调用、审批、暂停/接管与恢复操作都会出现在这里。每台机器的最近使用时间不逐令牌记录。
        </p>
        {error !== null && (
          <div className="d-fleet-error" role="alert" data-lf-activity-error="true">
            <b>群组活动读取失败：</b>
            {error}
            <button type="button" className="d-mini" data-lf-activity-retry="true" onClick={retry}>
              重试
            </button>
          </div>
        )}
        {read === null && loading && <p className="d-muted" role="status">正在读取群组活动…</p>}
        {audit !== null && audit.unreachable.length > 0 && (
          <div className="d-fleet-warn" role="status" data-lf-activity-unreachable="true">
            未应答的机器：{audit.unreachable.map((entry) => entry.name || entry.id.slice(0, 12)).join("、")}。它们的活动可能缺失。
          </div>
        )}
        {audit !== null && audit.members.length > 0 && (
          <div className="d-activity-members" data-lf-activity-members="true">
            {audit.members.map((member) => (
              <span key={member.id} className="d-tag">
                {member.name} {member.reachable ? `· ${member.rows ?? 0} 条` : "· 未应答"}
              </span>
            ))}
          </div>
        )}
        {audit !== null && rows.length === 0 && (
          <p className="d-muted" data-lf-activity-empty="true">当前没有群组活动记录。AI 调用、审批与接管操作会记录在这里。</p>
        )}
        {rows.length > 0 && (
          <div className="d-audit-list" data-lf-audit-list="true">
            <div className="d-audit-row d-audit-head" aria-hidden="true">
              <span>时间</span>
              <span>机器</span>
              <span>操作</span>
              <span>凭据</span>
              <span>结果</span>
            </div>
            {rows.map((row, index) => (
              <AuditRow key={`${row.tsMs ?? 0}-${row.trace ?? row.tool}-${index}`} row={row} status={status} />
            ))}
          </div>
        )}
        <div className="d-access-row d-fleet-actions">
          <button type="button" className="d-mini" data-lf-activity-refresh="true" disabled={loading} onClick={retry}>
            {loading ? "正在读取…" : "重新读取"}
          </button>
          <button type="button" className="d-mini" data-lf-activity-open-recovery="true" onClick={props.onOpenRecovery}>
            恢复
          </button>
          <button type="button" className="d-mini" data-lf-activity-open-group="true" onClick={props.onOpenGroupPanel}>
            打开群组面板
          </button>
        </div>
      </section>
    </div>
  );
}
