/**
 * Fleet pages in the Option D voice (Overview / Machines / Activity). Access lives in
 * `DAccess.tsx`. English is the page default; Chinese comes from the locale store. These replace
 * the legacy English Fleet components in the D shell: white ground, ink functional, orange only
 * for confirmation/brand, Inter + Noto SC, D radius and spacing.
 *
 * Reads stay bounded and explicit: Overview/Machines render the canonical status + one fleet read;
 * Activity reads the group audit once when opened (and on Retry), never polls. A failed read is a
 * named error with Retry, never an endless skeleton.
 */
import { useCallback, useEffect, useMemo, useState } from "react";
import type { FetchLike, HostlessActionResult, HostlessRead } from "../localApi";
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
  D_ROLE,
  dAnchorLine,
  dDeviceName,
  dFailureText,
  dGroupPhaseLabel,
  dMachineRows,
  dPresenceLabel,
  dSyncLine,
  type DMachineRow
} from "./dGroupCopy";
import { tr as trText, useLocale, useTr } from "./locale";
import { trayStopOrResume } from "./trayCopy";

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
  const tr = useTr();
  return <p className="d-muted" role="status">{tr("正在读取群组状态…", "Reading group status…")}</p>;
}

function FleetReadError(props: { message: string; onRetry: () => void }) {
  const tr = useTr();
  return (
    <div className="d-fleet-error" role="alert" data-lf-fleet-error="true">
      <b>{tr("群组读取失败：", "Failed to read group: ")}</b>
      {props.message}
      <button type="button" className="d-mini" data-lf-fleet-retry="true" onClick={props.onRetry}>
        {tr("重试", "Retry")}
      </button>
    </div>
  );
}

function roleWord(role: string): string {
  return D_ROLE[role] ?? role;
}

function PresenceTag({ presence }: { presence: string }) {
  const [locale] = useLocale();
  const label = dPresenceLabel(presence, locale);
  const tone = presence === "online" ? "green" : presence === "offline" ? "amber" : "";
  return (
    <span className={"d-tag " + tone} data-lf-presence={presence}>
      {label}
    </span>
  );
}

function MachineFacts(props: { row: DMachineRow; thisId: string | null }) {
  const tr = useTr();
  const { row } = props;
  return (
    <>
      <b>{row.name}</b>
      {row.isSelf && <span className="d-tag ink">{tr("本机", "This machine")}</span>}
      <span className="d-tag">{roleWord(row.role)}</span>
      <PresenceTag presence={row.presence} />
      {row.version !== null && <span className="d-muted">v{row.version}</span>}
    </>
  );
}

// ── Overview ─────────────────────────────────────────────────────────────────────────────────
export function DFleetOverview(props: DFleetCommonProps) {
  const tr = useTr();
  const { status, view } = props;
  if (status === null) return <FleetLoading />;
  const groupName = status.group?.name ?? "group";
  const fleet = props.fleetRead !== null && props.fleetRead.kind === "ok" ? props.fleetRead.value : null;
  const rows = dMachineRows(status, fleet);
  const pendingCount = status.sync.pendingProposals + status.pendingAcceptance.length;
  const recoveryNeeded = view.recoveryNeeded || status.recovery.needed;
  const conflict = view.adminConflict ?? status.sync.adminConflict ?? null;
  const error = props.fleetRead !== null && props.fleetRead.kind !== "ok" ? dFailureText(props.fleetRead) : null;
  const unreachableLine =
    fleet !== null && fleet.unreachable.length > 0
      ? tr(
          `不可达：${fleet.unreachable.map((entry) => `${entry.name}${entry.error !== null ? `（${entry.error}）` : ""}`).join("、")}。其余机器可能仍有更多新状态。`,
          `Unreachable: ${fleet.unreachable.map((entry) => `${entry.name}${entry.error !== null ? ` (${entry.error})` : ""}`).join(", ")}. Other machines may still have newer state.`
        )
      : null;
  return (
    <div className="d-fleet" data-lf-fleet-overview="true">
      {error !== null && <FleetReadError message={error} onRetry={props.onRetryFleet} />}
      {(conflict !== null || recoveryNeeded || pendingCount > 0) && (
        <div className="d-fleet-notices">
          {conflict !== null && (
            <div className="d-fleet-warn" role="alert" data-lf-overview-conflict="true">
              <b>{tr("管理员变更冲突：", "Admin change conflict: ")}</b>
              {tr("两项有效变更互相冲突，群组保持上一状态；只有锚点签名的恢复可以解除。", "Two valid changes conflict; the group stays at its previous state, and only an anchor-signed recovery can resolve it.")}
              <button type="button" className="d-mini" data-lf-overview-recovery="true" onClick={props.onOpenRecovery}>
                {tr("打开恢复", "Open recovery")}
              </button>
            </div>
          )}
          {conflict === null && recoveryNeeded && (
            <div className="d-fleet-warn" role="alert" data-lf-overview-recovery-needed="true">
              <b>{tr("群组需要恢复：", "Recovery needed: ")}</b>
              {tr("请使用离线锚点密钥签署恢复，或在群组面板中查看恢复状态。", "Sign a recovery with the offline anchor key, or check the recovery state in the group panel.")}
              <button type="button" className="d-mini" data-lf-overview-recovery="true" onClick={props.onOpenRecovery}>
                {tr("打开恢复", "Open recovery")}
              </button>
            </div>
          )}
          {pendingCount > 0 && (
            <div className="d-fleet-note" role="status" data-lf-overview-pending="true">
              <b>{tr("待处理变更：", "Pending changes: ")}</b>
              {tr(
                `${status.sync.pendingProposals} 项提案等待共同签署，${status.pendingAcceptance.length} 项等待这台机器接受。`,
                `${status.sync.pendingProposals} proposal${status.sync.pendingProposals === 1 ? "" : "s"} awaiting co-signing, ${status.pendingAcceptance.length} awaiting acceptance by this machine.`
              )}
              <button type="button" className="d-mini" data-lf-overview-proposals="true" onClick={props.onOpenProposals}>
                {tr("查看待处理变更", "View pending changes")}
              </button>
            </div>
          )}
        </div>
      )}

      <div className="d-fleet-grid">
        <section className="d-access-card" aria-labelledby="df-overview-group">
          <header className="d-access-card-head">
            <h3 id="df-overview-group">{tr("群组", "Group")}</h3>
            <span className="d-tag">{dGroupPhaseLabel(view)}</span>
          </header>
          <dl className="d-facts">
            <div>
              <dt>{tr("群组名称", "Group name")}</dt>
              <dd data-lf-group-name="true">{groupName}</dd>
            </div>
            <div>
              <dt>{tr("群组 ID", "Group ID")}</dt>
              <dd>
                <code data-lf-group-id="true">{status.group?.id ?? "—"}</code>
              </dd>
            </div>
            <div>
              <dt>{tr("本机角色", "This machine's role")}</dt>
              <dd data-lf-overview-role="true">{roleWord(status.role)}</dd>
            </div>
            <div>
              <dt>{tr("成员", "Members")}</dt>
              <dd>
                {tr(
                  `${status.members.length} 台 · 管理员 ${status.admins.length} 位`,
                  `${status.members.length} machine${status.members.length === 1 ? "" : "s"} · ${status.admins.length} admin${status.admins.length === 1 ? "" : "s"}`
                )}
              </dd>
            </div>
            <div>
              <dt>{tr("同步", "Sync")}</dt>
              <dd data-lf-overview-sync="true">{dSyncLine(status)}</dd>
            </div>
            <div>
              <dt>{tr("令牌世代", "Token epoch")}</dt>
              <dd>
                <code data-lf-overview-token-epoch="true">{status.tokenEpoch ?? "—"}</code>
              </dd>
            </div>
            <div>
              <dt>{tr("恢复锚点", "Recovery anchor")}</dt>
              <dd data-lf-anchor-state="true">{dAnchorLine(status)}</dd>
            </div>
            <div>
              <dt>{tr("恢复状态", "Recovery state")}</dt>
              <dd data-lf-overview-recovery-state="true">{recoveryNeeded ? tr("需要恢复", "Recovery needed") : tr("正常", "Normal")}</dd>
            </div>
          </dl>
          <div className="d-access-row d-fleet-actions">
            <button type="button" className="d-btn primary" data-lf-overview-add="true" onClick={props.onOpenAddMachine}>
              {tr("邀请机器", "Invite machine")}
            </button>
            <button type="button" className="d-btn" data-lf-overview-machines="true" onClick={() => props.onOpenMachine("")}>
              {tr("查看全部机器", "View all machines")}
            </button>
            <button type="button" className="d-mini" data-lf-overview-proposals-entry="true" onClick={props.onOpenProposals}>
              {tr("待处理变更", "Pending changes")}
            </button>
            <button type="button" className="d-mini" data-lf-overview-recovery-entry="true" onClick={props.onOpenRecovery}>
              {tr("恢复", "Recovery")}
            </button>
            <button type="button" className="d-mini" data-lf-overview-group-panel="true" onClick={props.onOpenGroupPanel}>
              {tr("打开群组面板", "Open group panel")}
            </button>
          </div>
        </section>

        <section className="d-access-card" aria-labelledby="df-overview-machines">
          <header className="d-access-card-head">
            <h3 id="df-overview-machines">{tr("机器", "Machines")}</h3>
            <span className="d-muted">
              {fleet !== null
                ? tr(`${fleet.peerOnline}/${fleet.total} 在线（本机观测）`, `${fleet.peerOnline}/${fleet.total} online (as seen by this machine)`)
                : tr("等待 Fleet 读取", "Waiting for Fleet read")}
            </span>
          </header>
          <div className="d-fleet-machine-list" data-lf-overview-machines-list="true">
            {rows.length === 0 && <p className="d-muted">{tr("还没有机器。邀请一台机器加入群组。", "No machines yet. Invite a machine to join the group.")}</p>}
            {rows.map((row) => (
              <div key={row.id} className="d-fleet-machine-row" data-lf-overview-machine={row.id}>
                <div className="d-fleet-machine-main">
                  <MachineFacts row={row} thisId={props.thisId} />
                  <span className="d-muted d-fleet-id">{row.id}</span>
                </div>
                <button type="button" className="d-mini" data-lf-overview-open-machine={row.id} onClick={() => props.onOpenMachine(row.id)}>
                  {row.isSelf ? tr("打开本机", "Open this machine") : tr("查看机器", "View machine")}
                </button>
              </div>
            ))}
          </div>
          {unreachableLine !== null && (
            <p className="d-muted" data-lf-overview-unreachable="true">
              {unreachableLine}
            </p>
          )}
          <div className="d-access-row d-fleet-actions">
            <button type="button" className="d-mini" data-lf-overview-open-activity="true" onClick={props.onOpenActivity}>
              {tr("查看群组 Activity", "View group Activity")}
            </button>
            <button type="button" className="d-mini" data-lf-overview-open-access="true" onClick={props.onOpenAccess}>
              {tr("查看接入与策略", "View access & policy")}
            </button>
          </div>
        </section>
      </div>
    </div>
  );
}

// ── Machines ─────────────────────────────────────────────────────────────────────────────────
type MachinesNotice =
  | { kind: "promote"; name: string }
  | { kind: "remove-pending"; name: string }
  | { kind: "removed"; name: string; adminRemoval: boolean };

function machinesNoticeText(notice: MachinesNotice): string {
  switch (notice.kind) {
    case "promote":
      return trText(
        `已为 ${notice.name} 发起管理员提升：目标机器需接受，其他管理员需共同签署；生效前本机仍按当前角色显示。`,
        `Started an admin promotion for ${notice.name}: the target machine must accept and other admins must co-sign; this machine keeps its current role until it takes effect.`
      );
    case "remove-pending":
      return trText(
        `已发起移除管理员 ${notice.name}：等待其他管理员共同签署；生效时令牌世代会推进，现有舰队令牌需重新签发。`,
        `Started removing admin ${notice.name}: waiting for other admins to co-sign; when it takes effect the token epoch advances and existing fleet tokens must be reissued.`
      );
    case "removed":
      return trText(
        `已移除 ${notice.name}：本机数据保留，重新加入需要管理员的新邀请${notice.adminRemoval ? "；令牌世代将推进，现有舰队令牌需重新签发" : ""}。`,
        `Removed ${notice.name}: local data is kept, and rejoining needs a fresh invite from an admin${notice.adminRemoval ? "; the token epoch will advance and existing fleet tokens must be reissued" : ""}.`
      );
  }
}

export function DFleetMachines(props: DFleetCommonProps) {
  const { status } = props;
  const tr = useTr();
  const [busyId, setBusyId] = useState<string | null>(null);
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);
  const [notice, setNotice] = useState<MachinesNotice | null>(null);
  const [error, setError] = useState<HostlessActionResult | null>(null);
  if (status === null) return <FleetLoading />;
  const fleet = props.fleetRead !== null && props.fleetRead.kind === "ok" ? props.fleetRead.value : null;
  const rows = dMachineRows(status, fleet);
  const isAdmin = status.role === "admin";
  const readError = props.fleetRead !== null && props.fleetRead.kind !== "ok" ? dFailureText(props.fleetRead) : null;
  const fleetNote =
    fleet === null
      ? tr(
          "Fleet 读取未完成，下面只显示本机规范成员表；在线状态可能不完整。",
          "The Fleet read did not complete; only this machine's canonical member list is shown below, so online status may be incomplete."
        )
      : tr(
          `在线状态来自本机观测：${fleet.peerOnline}/${fleet.total} 台其他机器可达。`,
          `Online status comes from this machine's observation: ${fleet.peerOnline}/${fleet.total} other machines reachable.`
        );
  const doPromote = async (row: DMachineRow) => {
    if (busyId !== null) return;
    setBusyId(row.id);
    setNotice(null);
    setError(null);
    const result = await promoteMember(row.id, { pair: false }, props.fetchFn);
    setBusyId(null);
    if (result.kind === "ok") {
      setNotice({ kind: "promote", name: row.name });
      void props.onChanged();
      return;
    }
    setError(result);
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
          ? { kind: "remove-pending", name: row.name }
          : { kind: "removed", name: row.name, adminRemoval: isAdminRemoval }
      );
      void props.onChanged();
      return;
    }
    setError(result);
  };
  return (
    <div className="d-fleet" data-lf-fleet-machines="true">
      {readError !== null && <FleetReadError message={readError} onRetry={props.onRetryFleet} />}
      {error !== null && (
        <div className="d-access-error" role="alert" data-lf-machines-error="true">
          {dFailureText(error)}
        </div>
      )}
      {notice !== null && (
        <div className="d-access-note" role="status" data-lf-machines-notice="true">
          {machinesNoticeText(notice)}
        </div>
      )}
      <section className="d-access-card" aria-labelledby="df-machines-title">
        <header className="d-access-card-head">
          <h3 id="df-machines-title">{tr("群组机器", "Group machines")}</h3>
          <span className="d-muted">{fleetNote}</span>
        </header>
        {!isAdmin && (
          <div className="d-access-gate" data-lf-gated-note="true">
            {tr(
              "只有管理员可以提升或移除成员；成员可以查看机器并打开远程只读观察。需要管理员操作时，请联系管理员在本机页面处理。",
              "Only admins can promote or remove members; members can view machines and open remote read-only observation. For admin actions, ask an admin to handle them on this machine's local page."
            )}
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
                  {row.isSelf ? tr("打开本机", "Open this machine") : tr("只读观察", "Read-only observation")}
                </button>
                {isAdmin && !row.isSelf && row.role !== "admin" && (
                  <button type="button" className="d-mini" data-lf-machine-promote={row.id} disabled={busyId !== null} onClick={() => void doPromote(row)}>
                    {busyId === row.id ? tr("提交中…", "Submitting…") : tr("提升为管理员", "Promote to admin")}
                  </button>
                )}
                {isAdmin && !row.isSelf && (confirmRemove === row.id ? (
                  <>
                    <button type="button" className="d-btn danger" data-lf-machine-confirm-remove={row.id} disabled={busyId !== null} onClick={() => void doRemove(row)}>
                      {busyId === row.id ? tr("移除中…", "Removing…") : tr("确认移除", "Confirm remove")}
                    </button>
                    <button type="button" className="d-mini" onClick={() => setConfirmRemove(null)}>
                      {tr("取消", "Cancel")}
                    </button>
                  </>
                ) : (
                  <button type="button" className="d-mini" data-lf-machine-remove={row.id} disabled={busyId !== null} onClick={() => setConfirmRemove(row.id)}>
                    {tr("移除", "Remove")}
                  </button>
                ))}
              </div>
            </div>
          ))}
        </div>
        <div className="d-access-row d-fleet-actions">
          <button type="button" className="d-btn primary" data-lf-machines-add="true" onClick={props.onOpenAddMachine}>
            {tr("邀请机器", "Invite machine")}
          </button>
          <button type="button" className="d-mini" data-lf-machines-proposals="true" onClick={props.onOpenProposals}>
            {tr(
              `待处理变更 ${status.sync.pendingProposals + status.pendingAcceptance.length}`,
              `Pending changes ${status.sync.pendingProposals + status.pendingAcceptance.length}`
            )}
          </button>
          <button type="button" className="d-mini" data-lf-machines-recovery="true" onClick={props.onOpenRecovery}>
            {tr("恢复", "Recovery")}
          </button>
          <button type="button" className="d-mini" data-lf-machines-group-panel="true" onClick={props.onOpenGroupPanel}>
            {tr("打开群组面板", "Open group panel")}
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
  return trText("活动", "Activity");
}

function dRowOutcome(row: HostlessAuditRow): string {
  if (row.refusalKind !== null && row.refusalKind !== undefined && row.refusalKind !== "") {
    return trText(`拒绝 · ${row.refusalKind}`, `Refused · ${row.refusalKind}`);
  }
  if (row.outcome === "ok" || row.outcome === "allowed" || row.outcome === "allow") return trText("成功", "Succeeded");
  if (row.outcome === "denied" || row.outcome === "refused" || row.outcome === "deny") return trText("已拒绝", "Denied");
  if (row.outcome === "ask") return trText("等待确认", "Awaiting approval");
  if (row.outcome === "error" || row.outcome === "failed") return trText("失败", "Failed");
  return row.outcome !== "" ? row.outcome : "—";
}

function dCredential(row: HostlessAuditRow): string {
  if (row.credentialKind !== null && row.credentialKind !== "") {
    const kind =
      row.credentialKind === "install_token"
        ? trText("安装令牌", "install token")
        : row.credentialKind === "fleet_token"
          ? trText("舰队令牌", "fleet token")
          : row.credentialKind;
    const id = row.credentialId !== "" ? row.credentialId : row.tokenId;
    return `${kind}${id !== "" ? ` ${id.slice(0, 12)}` : ""}`;
  }
  if (row.caller !== "") return row.caller;
  return trText("本机页面", "This page");
}

function AuditRow({ row, status }: { row: HostlessAuditRow; status: HostlessStatus | null }) {
  const tr = useTr();
  return (
    <div className="d-audit-row" data-lf-activity-row="true" data-lf-audit-tool={row.tool} data-lf-audit-outcome={row.outcome}>
      <span className="d-audit-time" data-lf-audit-time="true">{row.tsMs !== null ? formatMoment(row.tsMs) : "—"}</span>
      <span className="d-audit-machine">{dDeviceName(status, row.deviceId)}</span>
      <span className="d-audit-action">
        <code>{dRowAction(row)}</code>
        {row.status !== null && <span className="d-muted"> · HTTP {row.status}</span>}
        {row.durationMs !== null && <span className="d-muted"> · {row.durationMs}ms</span>}
        {row.epoch !== null && row.epoch !== undefined && <span className="d-muted">{tr(` · 世代 ${row.epoch}`, ` · epoch ${row.epoch}`)}</span>}
      </span>
      <span className="d-audit-credential">{dCredential(row)}</span>
      <span className="d-tag">{dRowOutcome(row)}</span>
    </div>
  );
}

export function DFleetActivity(props: DFleetCommonProps) {
  const { status, view } = props;
  const tr = useTr();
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
          <h3 id="df-activity-title">{tr("群组 Activity", "Group Activity")}</h3>
          <span className="d-muted">
            {audit !== null
              ? tr(
                  `来自可达机器 · 返回 ${audit.lines.length} 条${audit.partial ? "（部分机器未应答，记录不完整）" : ""}`,
                  `From reachable machines · ${audit.lines.length} row${audit.lines.length === 1 ? "" : "s"} returned${audit.partial ? " (some machines did not answer; the record is incomplete)" : ""}`
                )
              : loading
                ? tr("正在读取群组活动…", "Reading group activity…")
                : tr("按需读取", "Read on demand")}
          </span>
        </header>
        <p className="d-muted d-activity-note" data-lf-activity-note="true">
          {tr(
            `活动来自当前可达的机器，不保证是完整记录；仅本机历史留在本机。调用、任务与审计事件会出现在这里；本页没有暂停或审批入口。停止或恢复 AI：${trayStopOrResume(tr)}。每台机器的最近使用时间不逐令牌记录。`,
            `Activity comes from currently reachable machines and is not guaranteed to be a complete record; only this machine's history stays local. Calls, tasks and audit events appear here; this page has no pause or approval control. To stop or resume the AI: ${trayStopOrResume(tr)}. Each machine's last-used time is not recorded per token.`
          )}
        </p>
        {error !== null && (
          <div className="d-fleet-error" role="alert" data-lf-activity-error="true">
            <b>{tr("群组活动读取失败：", "Failed to read group activity: ")}</b>
            {error}
            <button type="button" className="d-mini" data-lf-activity-retry="true" onClick={retry}>
              {tr("重试", "Retry")}
            </button>
          </div>
        )}
        {read === null && loading && <p className="d-muted" role="status">{tr("正在读取群组活动…", "Reading group activity…")}</p>}
        {audit !== null && audit.unreachable.length > 0 && (
          <div className="d-fleet-warn" role="status" data-lf-activity-unreachable="true">
            {tr(
              `未应答的机器：${audit.unreachable.map((entry) => entry.name || entry.id.slice(0, 12)).join("、")}。它们的活动可能缺失。`,
              `Machines that did not answer: ${audit.unreachable.map((entry) => entry.name || entry.id.slice(0, 12)).join(", ")}. Their activity may be missing.`
            )}
          </div>
        )}
        {audit !== null && audit.members.length > 0 && (
          <div className="d-activity-members" data-lf-activity-members="true">
            {audit.members.map((member) => (
              <span key={member.id} className="d-tag">
                {member.name} {member.reachable
                  ? tr(`· ${member.rows ?? 0} 条`, `· ${member.rows ?? 0} row${(member.rows ?? 0) === 1 ? "" : "s"}`)
                  : tr("· 未应答", "· no answer")}
              </span>
            ))}
          </div>
        )}
        {audit !== null && rows.length === 0 && (
          <p className="d-muted" data-lf-activity-empty="true">
            {tr("当前没有群组活动记录。AI 调用与任务事件会记录在这里（本页无审批或暂停入口）。", "No group activity recorded yet. AI calls and task events are recorded here (this page has no approval or pause control).")}
          </p>
        )}
        {rows.length > 0 && (
          <div className="d-audit-list" data-lf-audit-list="true">
            <div className="d-audit-row d-audit-head" aria-hidden="true">
              <span>{tr("时间", "Time")}</span>
              <span>{tr("机器", "Machine")}</span>
              <span>{tr("操作", "Action")}</span>
              <span>{tr("凭据", "Credential")}</span>
              <span>{tr("结果", "Result")}</span>
            </div>
            {rows.map((row, index) => (
              <AuditRow key={`${row.tsMs ?? 0}-${row.trace ?? row.tool}-${index}`} row={row} status={status} />
            ))}
          </div>
        )}
        <div className="d-access-row d-fleet-actions">
          <button type="button" className="d-mini" data-lf-activity-refresh="true" disabled={loading} onClick={retry}>
            {loading ? tr("正在读取…", "Reading…") : tr("重新读取", "Reload")}
          </button>
          <button type="button" className="d-mini" data-lf-activity-open-recovery="true" onClick={props.onOpenRecovery}>
            {tr("恢复", "Recovery")}
          </button>
          <button type="button" className="d-mini" data-lf-activity-open-group="true" onClick={props.onOpenGroupPanel}>
            {tr("打开群组面板", "Open group panel")}
          </button>
        </div>
      </section>
    </div>
  );
}
