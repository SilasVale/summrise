/**
 * Group pages for the local navigation redesign: 群组 · 总览 / 机器 / 活动.
 *
 * Scope: `DPageShell` (owned by LocalApp) draws the page header, the 总览/机器/活动 tabs and the
 * group-management header button; these components render ONLY the page body. Every page is
 * read-only: no promote/remove/approve/recover/rename call is ever made here, and no task can be
 * allowed, denied, paused, taken over or ended here. Management stays in the existing group panel
 * (`DGroupPanel`) behind `onOpenProposals` / `onOpenRecovery` / `onOpenGroupPanel` /
 * `onOpenAddMachine`; `打开` switches the current machine and returns to the workbench.
 *
 * Reads are bounded and explicit: each page reads on mount and on an operator retry / refresh,
 * never on a timer. `status` / `fleetRead` come from LocalApp; proposals, recovery, invites and
 * audit are read through the existing hostless readers. Every failure, empty and unknown state is
 * drawn as itself — online counts, pending counts, activity rows and invites are never filled in.
 *
 * Palette (Option D, WCAG AA checked in `dGroupPages.css`): white ground, ink `#121318` functional,
 * amber `#fff8ec` / `#7a4700` for pending and read-only, green `#0e7a49` on `#ecf8f2` for online
 * and ready only with a text label, no blue/purple functional accent, no dark mode.
 */
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type JSX,
  type KeyboardEvent,
  type ReactNode
} from "react";
import type { FetchLike, HostlessRead } from "../localApi";
import { readHostlessAudit, readHostlessProposals, readHostlessRecovery } from "../localApi";
import type { DFleetCommonProps } from "./DFleet";
import type {
  HostlessAuditRow,
  HostlessProposals,
  HostlessRecoveryView,
  HostlessStatus
} from "./localGroupModel";
import { copyText, formatMoment } from "./LocalGroupShared";
import { D_ROLE, D_SYNC, dFailureText } from "./dGroupCopy";
import { useLocale, useTr } from "./locale";
import {
  GROUP_ACTIVITY_AUDIT_LIMIT,
  GROUP_AUDIT_LIMIT,
  GROUP_RECENT_ACTIVITY_COUNT,
  activityCategoryLabel,
  activityCounts,
  activityMachineRows,
  activityOfflineNames,
  activityReachableCount,
  activityWindowHasMore,
  activityWindowTruncated,
  buildActivityRows,
  filterActivityRows,
  formatLocalFull,
  groupActivityRows,
  groupFleetCounts,
  groupMemberRows,
  groupPendingCount,
  pendingChangeInitiator,
  pendingChangeItems,
  pendingChangeTitle,
  readGroupInvitesPage,
  relativeDuration,
  relativeTime,
  shortId,
  type ActivityAuditState,
  type ActivityFilter,
  type ActivityRowView,
  type GroupInvitesPage,
  type GroupMemberRow,
  type PendingChangeItem,
  type Tr
} from "./groupPageData";
import "./dGroupPages.css";

/** Common props for every group page body. `onOpenMachines` is optional; see its doc. */
export type DGroupCommonProps = DFleetCommonProps & {
  /**
   * Optional: switch to the Group · Machines tab. The page shell / LocalApp owns tab routing, so
   * callers pass `() => goFleet("machines")`. When omitted the shortcut to the machines tab is
   * simply not drawn (the overview's "全部机器" link and the activity page's "前往群组 · 机器").
   */
  onOpenMachines?: () => void;
};

// ── Bounded read hook ────────────────────────────────────────────────────────────────────────

/**
 * One hostless read on enable and on explicit `reload()`, with unmount safety. Never polls and
 * never re-reads because a parent re-rendered; a null read while enabled counts as loading, so
 * the first paint says "reading" rather than flashing an empty state.
 */
function useGroupRead<T>(
  load: (fetchFn: FetchLike) => Promise<HostlessRead<T>>,
  fetchFn: FetchLike,
  enabled: boolean
): { read: HostlessRead<T> | null; loading: boolean; reload: () => void } {
  const [read, setRead] = useState<HostlessRead<T> | null>(null);
  const [loading, setLoading] = useState(false);
  const [tick, setTick] = useState(0);
  const loadRef = useRef(load);
  loadRef.current = load;
  useEffect(() => {
    if (!enabled) {
      setLoading(false);
      return;
    }
    let alive = true;
    setLoading(true);
    void loadRef.current(fetchFn).then((result) => {
      if (!alive) return;
      setLoading(false);
      setRead(result);
    });
    return () => {
      alive = false;
    };
  }, [enabled, fetchFn, tick]);
  const reload = useCallback(() => setTick((value) => value + 1), []);
  return { read, loading: loading || (enabled && read === null), reload };
}

// ── Icons (monochrome 1.8px stroke, 14–19px, matching the local page's icon set) ─────────────

type IconName =
  | "machine"
  | "users"
  | "shield"
  | "anchor"
  | "clock"
  | "activity"
  | "info"
  | "search"
  | "arrow"
  | "chevron"
  | "copy"
  | "more"
  | "alert"
  | "link"
  | "refresh"
  | "lock"
  | "check"
  | "close";

function Icon({ name, size = 16 }: { name: IconName; size?: number }): JSX.Element {
  const common = {
    width: size,
    height: size,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.8,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true,
    focusable: "false" as const
  };
  switch (name) {
    case "machine":
      return (
        <svg {...common}>
          <rect x="3" y="4" width="18" height="12" rx="2" />
          <path d="M8 20h8M12 16v4" />
        </svg>
      );
    case "users":
      return (
        <svg {...common}>
          <circle cx="9" cy="8" r="3" />
          <path d="M3 20a6 6 0 0 1 12 0M16 5.5a3 3 0 0 1 0 5.8M17 20a5.5 5.5 0 0 0-2-4.3" />
        </svg>
      );
    case "shield":
      return (
        <svg {...common}>
          <path d="M12 3 5 6v6c0 4.2 2.9 7.6 7 9 4.1-1.4 7-4.8 7-9V6l-7-3Z" />
          <path d="m9 12 2 2 4-4" />
        </svg>
      );
    case "anchor":
      return (
        <svg {...common}>
          <circle cx="12" cy="5" r="2.2" />
          <path d="M12 7.2V21M5 13a7 7 0 0 0 14 0M3 13h4M17 13h4" />
        </svg>
      );
    case "clock":
      return (
        <svg {...common}>
          <circle cx="12" cy="12" r="9" />
          <path d="M12 7v5l3 2" />
        </svg>
      );
    case "activity":
      return (
        <svg {...common}>
          <path d="M3 12h4l2.5-7 4 14 2.5-7h5" />
        </svg>
      );
    case "info":
      return (
        <svg {...common}>
          <circle cx="12" cy="12" r="9" />
          <path d="M12 11v5M12 7.5v.01" />
        </svg>
      );
    case "search":
      return (
        <svg {...common}>
          <circle cx="11" cy="11" r="7" />
          <path d="m20 20-3.5-3.5" />
        </svg>
      );
    case "arrow":
      return (
        <svg {...common}>
          <path d="M5 12h14M13 6l6 6-6 6" />
        </svg>
      );
    case "chevron":
      return (
        <svg {...common}>
          <path d="m9 6 6 6-6 6" />
        </svg>
      );
    case "copy":
      return (
        <svg {...common}>
          <rect x="9" y="9" width="11" height="11" rx="2" />
          <path d="M5 15V6a2 2 0 0 1 2-2h9" />
        </svg>
      );
    case "more":
      return (
        <svg {...common}>
          <circle cx="5" cy="12" r="1.4" fill="currentColor" stroke="none" />
          <circle cx="12" cy="12" r="1.4" fill="currentColor" stroke="none" />
          <circle cx="19" cy="12" r="1.4" fill="currentColor" stroke="none" />
        </svg>
      );
    case "alert":
      return (
        <svg {...common}>
          <path d="M12 4 2.8 20h18.4L12 4Z" />
          <path d="M12 10v4M12 17.5v.01" />
        </svg>
      );
    case "link":
      return (
        <svg {...common}>
          <path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1.5 1.5" />
          <path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1.5-1.5" />
        </svg>
      );
    case "refresh":
      return (
        <svg {...common}>
          <path d="M20 11a8 8 0 0 0-14.9-3M4 4v4h4" />
          <path d="M4 13a8 8 0 0 0 14.9 3M20 20v-4h-4" />
        </svg>
      );
    case "lock":
      return (
        <svg {...common}>
          <rect x="4" y="10" width="16" height="10" rx="2" />
          <path d="M8 10V7a4 4 0 0 1 8 0v3" />
        </svg>
      );
    case "check":
      return (
        <svg {...common}>
          <path d="m5 12 4.5 4.5L19 7" />
        </svg>
      );
    case "close":
      return (
        <svg {...common}>
          <path d="m6 6 12 12M18 6 6 18" />
        </svg>
      );
  }
}

// ── Small shared pieces ──────────────────────────────────────────────────────────────────────

type TagTone = "green" | "amber" | "gray" | "red" | "ink";

function Tag({ tone, children, hook }: { tone?: TagTone; children: ReactNode; hook?: string }): JSX.Element {
  return (
    <span className={"d-group-tag" + (tone !== undefined ? ` is-${tone}` : "")} data-lf-group-tag={hook}>
      {children}
    </span>
  );
}

function PresenceTag({ presence }: { presence: string }): JSX.Element {
  const [locale] = useLocale();
  const tone = presence === "online" ? "online" : presence === "offline" ? "offline" : "unknown";
  const label =
    locale === "zh"
      ? presence === "online"
        ? "在线"
        : presence === "offline"
          ? "离线"
          : "尚未观测"
      : presence === "online"
        ? "Online"
        : presence === "offline"
          ? "Offline"
          : "Not observed yet";
  return (
    <span className={"d-group-presence is-" + tone} data-lf-group-presence={presence} data-lf-presence={presence}>
      <i aria-hidden="true" />
      {label}
    </span>
  );
}

function LoadingLine({
  children,
  hook,
  activity
}: {
  children: ReactNode;
  hook?: string;
  activity?: boolean;
}): JSX.Element {
  return (
    <p
      className="d-group-loading"
      role="status"
      data-lf-group-loading={hook ?? "true"}
      data-lf-activity-loading={activity === true ? "true" : undefined}
    >
      {children}
    </p>
  );
}

type NoticeFlag = "out-of-sync" | "recovery-needed" | "admin-conflict" | "invite-reissue";

function ReadError(props: {
  label: string;
  text: string;
  onRetry?: () => void;
  hook: string;
  retryHook?: string;
  fleetRetry?: boolean;
  fleetWarning?: boolean;
  activityError?: boolean;
  activityRetry?: boolean;
}): JSX.Element {
  const tr = useTr();
  return (
    <div
      className="d-group-alert is-error"
      role="alert"
      data-lf-group-error={props.hook}
      data-lf-group-fleet-warning={props.fleetWarning === true ? "true" : undefined}
      data-lf-activity-error={props.activityError === true ? "true" : undefined}
    >
      <Icon name="alert" size={15} />
      <div className="d-group-alert-body">
        <b>{props.label}</b>
        <span>{props.text}</span>
      </div>
      {props.onRetry !== undefined && (
        <button
          type="button"
          className="d-group-btn is-mini"
          data-lf-group-retry={props.retryHook ?? props.hook}
          data-lf-group-retry-fleet={props.fleetRetry === true ? "true" : undefined}
          data-lf-activity-retry={props.activityRetry === true ? "true" : undefined}
          onClick={props.onRetry}
        >
          {tr("重试", "Retry")}
        </button>
      )}
    </div>
  );
}

function Notice(props: {
  tone: "amber" | "neutral";
  children: ReactNode;
  hook: string;
  role?: "status" | "alert" | "note";
  flag?: NoticeFlag;
}): JSX.Element {
  return (
    <div
      className={"d-group-notice is-" + props.tone}
      role={props.role ?? "status"}
      data-lf-group-notice={props.hook}
      data-lf-group-out-of-sync={props.flag === "out-of-sync" ? "true" : undefined}
      data-lf-group-recovery-needed={props.flag === "recovery-needed" ? "true" : undefined}
      data-lf-group-admin-conflict={props.flag === "admin-conflict" ? "true" : undefined}
      data-lf-group-invite-reissue={props.flag === "invite-reissue" ? "true" : undefined}
    >
      {props.children}
    </div>
  );
}

function CardHead(props: {
  icon: IconName;
  id: string;
  title: string;
  sub?: ReactNode;
  actions?: ReactNode;
}): JSX.Element {
  return (
    <div className="d-group-card-head">
      <div className="d-group-card-heading">
        <span className="d-group-card-icon" aria-hidden="true">
          <Icon name={props.icon} size={16} />
        </span>
        <div className="d-group-card-heading-text">
          <h2 id={props.id}>{props.title}</h2>
          {props.sub !== undefined && <p className="d-group-card-sub">{props.sub}</p>}
        </div>
      </div>
      {props.actions !== undefined && <div className="d-group-head-actions">{props.actions}</div>}
    </div>
  );
}

function StatCard(props: {
  icon: IconName;
  label: string;
  value: ReactNode;
  badge?: ReactNode;
  sub: ReactNode;
  hook: string;
  valueHook?: string;
}): JSX.Element {
  return (
    <div className="d-group-stat" data-lf-group-stat={props.hook}>
      <div className="d-group-stat-head">
        <span className="d-group-stat-icon" aria-hidden="true">
          <Icon name={props.icon} size={15} />
        </span>
        <span className="d-group-stat-label">{props.label}</span>
      </div>
      <div className="d-group-stat-value" data-lf-group-stat-value={props.valueHook}>
        {props.value}
        {props.badge}
      </div>
      <div className="d-group-stat-sub">{props.sub}</div>
    </div>
  );
}

function GroupPageLoading({ page }: { page: "overview" | "machines" | "activity" }): JSX.Element {
  const tr = useTr();
  const line = <LoadingLine>{tr("正在读取群组状态…", "Reading group status…")}</LoadingLine>;
  if (page === "overview") {
    return (
      <div className="d-group-page d-group-overview" data-lf-group-overview="true">
        {line}
      </div>
    );
  }
  if (page === "machines") {
    return (
      <div className="d-group-page d-group-machines" data-lf-group-machines="true">
        {line}
      </div>
    );
  }
  return (
    <div className="d-group-page d-group-activity" data-lf-group-activity="true">
      {line}
    </div>
  );
}

function activityIcon(category: ActivityRowView["category"]): IconName {
  if (category === "group") return "users";
  if (category === "access") return "lock";
  return "activity";
}

function outcomeTagClass(tone: ActivityRowView["outcomeTone"]): string {
  if (tone === "ok") return "is-green";
  if (tone === "warn") return "is-amber";
  if (tone === "danger") return "is-red";
  return "is-gray";
}

function ActivityRowItem({ view, hook }: { view: ActivityRowView; hook: "recent" | "activity" }): JSX.Element {
  const isActivity = hook === "activity";
  return (
    <li
      className="d-group-trow"
      data-lf-activity-row={isActivity ? "true" : undefined}
      data-lf-group-activity-row={isActivity ? view.key : undefined}
      data-lf-activity-kind={isActivity ? view.category : undefined}
      data-lf-activity-category={isActivity ? view.category : undefined}
      data-lf-group-recent-row={isActivity ? undefined : view.key}
      data-lf-audit-tool={view.row.tool}
      data-lf-audit-outcome={view.row.outcome}
      data-lf-group-activity-category={view.category}
    >
      <span className={"d-group-trow-icon is-" + view.category} aria-hidden="true">
        <Icon name={activityIcon(view.category)} size={15} />
      </span>
      <div className="d-group-trow-main">
        <div className="d-group-trow-title">{view.title}</div>
        <div className="d-group-trow-meta">
          {view.meta.map((part, index) => (
            <span key={index}>
              {index > 0 && (
                <span className="d-group-sep" aria-hidden="true">
                  {" · "}
                </span>
              )}
              {part}
            </span>
          ))}
          {view.meta.length > 0 && (
            <span className="d-group-sep" aria-hidden="true">
              {" · "}
            </span>
          )}
          <span
            className={"d-group-tag " + outcomeTagClass(view.outcomeTone)}
            data-lf-group-activity-outcome={view.outcomeTone}
          >
            {view.outcome}
          </span>
        </div>
      </div>
      {view.iso !== null ? (
        <time
          className="d-group-trow-time"
          dateTime={view.iso}
          title={view.fullTime}
          data-lf-group-activity-time="true"
          data-lf-activity-time="true"
        >
          {view.clock}
        </time>
      ) : (
        <span className="d-group-trow-time" title={view.fullTime} data-lf-group-activity-time="true" data-lf-activity-time="true">
          {view.clock}
        </span>
      )}
    </li>
  );
}

function machineSubline(row: GroupMemberRow, tr: Tr): string {
  const role = D_ROLE[row.role] ?? (row.role !== "" ? row.role : tr("成员", "Member"));
  if (row.isSelf) return tr(`这台机器 · ${role}`, `This machine · ${role}`);
  return tr(`机器 ID ${shortId(row.id)}`, `Machine ID ${shortId(row.id)}`);
}

function MachineNameCell({ row, tr }: { row: GroupMemberRow; tr: Tr }): JSX.Element {
  return (
    <div className="d-group-member">
      <span className="d-group-member-icon" aria-hidden="true">
        <Icon name="machine" size={15} />
      </span>
      <div className="d-group-member-text">
        <div className="d-group-member-name">
          <b title={row.id}>{row.name}</b>
          {row.isSelf && <span className="d-group-self-tag">{tr("本机", "This machine")}</span>}
        </div>
        <div className="d-group-member-sub" title={row.id}>
          {machineSubline(row, tr)}
        </div>
      </div>
    </div>
  );
}

function lastSeenText(row: GroupMemberRow, now: number, tr: Tr): string {
  if (row.lastSeenMs !== null) return relativeTime(row.lastSeenMs, now, tr);
  if (row.presence === "online") return tr("刚刚", "Just now");
  return "—";
}

// ── 群组 · 总览 ───────────────────────────────────────────────────────────────────────────────

function OverviewPendingItem(props: {
  item: PendingChangeItem;
  status: HostlessStatus;
  tr: Tr;
  now: number;
}): JSX.Element {
  const { item, status, tr, now } = props;
  const initiator = pendingChangeInitiator(item, status, tr);
  const changeRef =
    item.generation !== null
      ? tr(`变更 #${item.generation}`, `Change #${item.generation}`)
      : item.proposalId !== null
        ? tr(`变更 ${shortId(item.proposalId)}`, `Change ${shortId(item.proposalId)}`)
        : tr("变更", "Change");
  const created = item.createdMs !== null ? relativeTime(item.createdMs, now, tr) : null;
  const pct =
    item.required > 0 ? Math.max(0, Math.min(100, Math.round((item.collected / item.required) * 100))) : 0;
  return (
    <li
      className="d-group-pending-item"
      data-lf-group-pending-item={item.key}
      data-lf-group-pending={item.proposalId ?? item.key}
      data-lf-group-pending-kind={item.kind}
      data-lf-group-pending-state={item.state}
    >
      <div className="d-group-pending-title">{pendingChangeTitle(item, tr)}</div>
      <div className="d-group-pending-meta">
        <span>{tr(`发起人 ${initiator}`, `Opened by ${initiator}`)}</span>
        <span>{changeRef}</span>
        {created !== null && (
          <span title={item.createdMs !== null ? formatLocalFull(item.createdMs) : undefined}>{created}</span>
        )}
      </div>
      {item.required > 0 && (
        <>
          <div className="d-group-progress-row">
            <span data-lf-group-pending-progress="true">
              {tr(`确认进度 ${item.collected} / ${item.required}`, `Confirmation progress ${item.collected} / ${item.required}`)}
            </span>
            <span>
              {item.missing > 0
                ? tr(`还需 ${item.missing} 位管理员`, `${item.missing} more admin${item.missing === 1 ? "" : "s"} needed`)
                : tr("签署已收齐", "All signatures collected")}
            </span>
          </div>
          <div
            className="d-group-progress"
            role="progressbar"
            aria-valuemin={0}
            aria-valuemax={item.required}
            aria-valuenow={Math.min(item.collected, item.required)}
            aria-label={tr(
              `确认进度 ${item.collected} / ${item.required}`,
              `Confirmation progress ${item.collected} / ${item.required}`
            )}
          >
            <span style={{ width: `${pct}%` }} />
          </div>
        </>
      )}
      {item.required === 0 && (
        <div className="d-group-progress-row">
          <span data-lf-group-pending-progress="true">
            {item.needsMyAcceptance
              ? tr("等待这台机器接受", "Waiting for this machine to accept")
              : tr("等待管理员共同确认", "Waiting for admin co-signing")}
          </span>
          {item.missingNames.length > 0 && (
            <span>{tr(`还需：${item.missingNames.join("、")}`, `Needed: ${item.missingNames.join(", ")}`)}</span>
          )}
        </div>
      )}
      {item.expiresMs !== null && (
        <div className="d-group-pending-expiry">
          {tr(`过期 ${formatMoment(item.expiresMs)}`, `Expires ${formatMoment(item.expiresMs)}`)}
        </div>
      )}
    </li>
  );
}

function OverviewBody(props: DGroupCommonProps & { status: HostlessStatus }): JSX.Element {
  const {
    status,
    view,
    thisId,
    thisName,
    fleetRead,
    fetchFn,
    onRetryFleet,
    onOpenMachine,
    onOpenAddMachine,
    onOpenProposals,
    onOpenRecovery,
    onOpenGroupPanel,
    onOpenActivity
  } = props;
  const tr = useTr();
  const now = Date.now();
  const canRead = view.canReadFleet;
  const isAdmin = status.role === "admin";

  const fleet = fleetRead !== null && fleetRead.kind === "ok" ? fleetRead.value : null;
  const fleetFailure = fleetRead !== null && fleetRead.kind !== "ok" ? fleetRead : null;
  const fleetLoading = canRead && fleetRead === null;
  const rows = useMemo(() => groupMemberRows(status, fleet, thisId), [status, fleet, thisId]);
  const counts = useMemo(() => groupFleetCounts(rows), [rows]);
  const selfRow = rows.find((row) => row.isSelf);
  const selfName = selfRow?.name ?? (thisName.trim() !== "" ? thisName.trim() : "—");
  const groupName = status.group?.name ?? "group";
  const groupId = status.group?.id ?? null;
  const offlineNames = rows.filter((row) => row.presence === "offline").map((row) => row.name);
  const recoveryNeeded = view.recoveryNeeded || status.recovery.needed;
  const adminConflict = view.adminConflict ?? status.sync.adminConflict ?? null;

  const proposalsState = useGroupRead((fn) => readHostlessProposals(fn), fetchFn, canRead);
  const auditState = useGroupRead((fn) => readHostlessAudit(GROUP_AUDIT_LIMIT, fn), fetchFn, canRead);
  const [pendingDismissed, setPendingDismissed] = useState(false);

  const proposals = proposalsState.read !== null && proposalsState.read.kind === "ok" ? proposalsState.read.value : null;
  const proposalsError =
    !proposalsState.loading && proposalsState.read !== null && proposalsState.read.kind !== "ok"
      ? dFailureText(proposalsState.read)
      : null;
  const pendingStatusCount = groupPendingCount(status);
  const pendingItems = useMemo(
    () => pendingChangeItems(status, proposals, selfName === "—" ? thisName : selfName),
    [status, proposals, selfName, thisName]
  );
  const pendingCount = Math.max(pendingStatusCount, pendingItems.length);
  const maxRequired = pendingItems.reduce((max, item) => Math.max(max, item.required), 0);

  const audit = auditState.read !== null && auditState.read.kind === "ok" ? auditState.read.value : null;
  const auditError =
    !auditState.loading && auditState.read !== null && auditState.read.kind !== "ok" ? dFailureText(auditState.read) : null;
  const recentViews = useMemo(
    () => (audit !== null ? buildActivityRows(audit.lines, status, tr).slice(0, GROUP_RECENT_ACTIVITY_COUNT) : []),
    [audit, status, tr]
  );
  const auditReachable =
    audit === null
      ? 0
      : audit.members.length > 0
        ? audit.members.filter((member) => member.reachable).length
        : Math.max(0, rows.length - audit.unreachable.length);

  // Online stat: real counts only when the fleet read answered; otherwise an explicit unknown.
  let onlineValue: string;
  let onlineBadge: ReactNode = null;
  let onlineSub: ReactNode;
  if (!canRead) {
    onlineValue = `— / ${Math.max(rows.length, status.members.length)}`;
    onlineBadge = <Tag tone="gray">{tr("未读取", "Not read")}</Tag>;
    onlineSub = tr("群组状态读取失败，未读取在线状态", "Group state read failed; online status not read");
  } else if (fleetLoading) {
    onlineValue = `— / ${Math.max(rows.length, status.members.length)}`;
    onlineBadge = <Tag tone="gray">{tr("读取中", "Reading")}</Tag>;
    onlineSub = tr("正在读取在线状态…", "Reading online status…");
  } else if (fleetFailure !== null) {
    onlineValue = `— / ${status.members.length}`;
    onlineBadge = <Tag tone="amber">{tr("读取失败", "Read failed")}</Tag>;
    onlineSub = tr("在线状态读取失败；成员列表仍来自本机规范状态", "Online status failed; members still come from this machine's canonical state");
  } else {
    const allOnline = counts.online === counts.total && counts.total > 0 && counts.unknown === 0;
    onlineValue = `${counts.online} / ${counts.total}`;
    if (allOnline) {
      onlineBadge = <Tag tone="green">{tr("全部在线", "All online")}</Tag>;
      onlineSub = tr("每台机器都直接可达", "Every machine is directly reachable");
    } else if (counts.offline > 0) {
      onlineBadge = <Tag tone="amber">{tr(`${counts.offline} 台离线`, `${counts.offline} offline`)}</Tag>;
      onlineSub =
        offlineNames.length > 0
          ? tr(`${offlineNames.join("、")} 当前离线；离线机器仍保留在群组里`, `${offlineNames.join(", ")} offline now; offline machines stay in the group`)
          : tr(`${counts.offline} 台机器当前离线`, `${counts.offline} machine(s) offline now`);
    } else {
      onlineBadge = <Tag tone="gray">{tr("尚未观测", "Not observed")}</Tag>;
      onlineSub = tr(`有 ${counts.unknown} 台机器尚未观测到在线状态`, `${counts.unknown} machine(s) not observed yet`);
    }
  }

  const roleValue = D_ROLE[status.role] ?? (status.role !== "" ? status.role : "—");
  const pendingSub =
    pendingCount === 0
      ? tr("当前没有待确认变更", "No pending changes")
      : maxRequired > 0
        ? tr(`需要 ${maxRequired} 位管理员共同确认`, `Needs ${maxRequired} admin${maxRequired === 1 ? "" : "s"} to co-sign`)
        : tr("等待管理员确认或机器接受", "Waiting for admin confirmation or machine acceptance");
  const anchorBadge = recoveryNeeded ? (
    <Tag tone="amber">{tr("需要恢复", "Recovery needed")}</Tag>
  ) : status.anchor.configured ? (
    <Tag tone="green">{tr("离线保存", "Kept offline")}</Tag>
  ) : null;
  const anchorSub = recoveryNeeded
    ? status.anchor.fingerprint !== null
      ? tr(`需要锚点签名的恢复 · 指纹 ${status.anchor.fingerprint}`, `Needs anchor-signed recovery · fingerprint ${status.anchor.fingerprint}`)
      : tr("需要锚点签名的恢复", "Needs anchor-signed recovery")
    : status.anchor.configured
      ? status.anchor.fingerprint !== null
        ? tr(`ed25519 · 指纹 ${status.anchor.fingerprint}`, `ed25519 · fingerprint ${status.anchor.fingerprint}`)
        : tr("ed25519 · 已配置", "ed25519 · configured")
      : tr("未配置：移除管理员或离开群组前需要配置", "Not configured: needed before removing an admin or leaving");
  const anchorStat = recoveryNeeded ? "needed" : status.anchor.configured ? "configured" : "unconfigured";

  return (
    <div className="d-group-page d-group-overview" data-lf-group-overview="true">
      {fleetFailure !== null && (
        <ReadError
          label={tr("在线状态读取失败：", "Could not read online status: ")}
          text={
            fleetFailure.kind === "unavailable"
              ? tr("此版本未提供群组在线状态读取。", "Online status is not available on this build.")
              : dFailureText(fleetFailure)
          }
          onRetry={onRetryFleet}
          hook="fleet"
          retryHook="fleet"
          fleetRetry
          fleetWarning
        />
      )}
      {!canRead && (
        <Notice tone="amber" hook="status-unread" role="status">
          {tr(
            "群组状态读取失败，当前显示缓存信息；在线状态、待确认明细与最近活动尚未读取。请使用页面顶部提示中的「重试」重新读取群组状态。",
            "The group state read failed, so cached information is shown; online status, pending details and recent activity have not been read. Use Retry in the page-level notice to read the group state again."
          )}
        </Notice>
      )}

      <div className="d-group-stats" data-lf-group-stats="true">
        <StatCard
          icon="machine"
          label={tr("在线机器", "Online machines")}
          value={<span data-lf-group-online-count="true">{onlineValue}</span>}
          badge={onlineBadge}
          sub={onlineSub}
          hook="online"
          valueHook="online"
        />
        <StatCard
          icon="shield"
          label={tr("我的角色", "My role")}
          value={<span data-lf-group-my-role={status.role || "unknown"}>{roleValue}</span>}
          sub={tr(`这台机器 ${selfName}`, `This machine: ${selfName}`)}
          hook="role"
          valueHook="role"
        />
        <StatCard
          icon="clock"
          label={tr("待确认变更", "Pending changes")}
          value={<span data-lf-group-pending-count="true">{pendingCount}</span>}
          badge={
            pendingCount > 0 ? (
              <Tag tone="amber">{tr("等待确认", "Awaiting approval")}</Tag>
            ) : (
              <Tag tone="gray">{tr("无", "None")}</Tag>
            )
          }
          sub={pendingSub}
          hook="pending"
          valueHook="pending"
        />
        <StatCard
          icon="anchor"
          label={tr("恢复锚点", "Recovery anchor")}
          value={
            <span data-lf-group-anchor-stat={anchorStat}>
              {status.anchor.configured ? tr("已配置", "Configured") : tr("未配置", "Not configured")}
            </span>
          }
          badge={anchorBadge}
          sub={anchorSub}
          hook="anchor"
          valueHook="anchor"
        />
      </div>

      <div className="d-group-grid">
        <section
          className="d-group-card d-group-members-card"
          data-lf-group-members="true"
          data-lf-group-member-card="true"
          aria-labelledby="dgp-members-title"
        >
          <CardHead
            icon="users"
            id="dgp-members-title"
            title={tr("成员机器", "Member machines")}
            sub={tr(
              "群组里的机器、角色与在线状态；打开机器会切换顶栏当前机器。",
              "The machines in the group, their roles and online state; opening a machine switches the topbar's current machine."
            )}
            actions={
              props.onOpenMachines !== undefined ? (
                <button
                  type="button"
                  className="d-group-btn is-mini"
                  data-lf-group-all-machines="true"
                  onClick={props.onOpenMachines}
                >
                  {tr("全部机器", "All machines")}
                  <Icon name="arrow" size={12} />
                </button>
              ) : undefined
            }
          />
          {rows.length === 0 ? (
            <div className="d-group-empty is-compact" data-lf-group-members-empty="true">
              <p className="d-group-empty-title">{tr("还没有机器", "No machines yet")}</p>
              <p className="d-group-empty-text">{tr("邀请一台机器加入群组。", "Invite a machine to join the group.")}</p>
              <button
                type="button"
                className="d-group-btn primary"
                data-lf-group-members-invite="true"
                onClick={onOpenAddMachine}
              >
                {tr("邀请机器", "Invite a machine")}
              </button>
            </div>
          ) : (
            <div className="d-group-table-wrap">
              <table
                className="d-group-table"
                data-lf-group-member-table="true"
                data-lf-machine-table="true"
                aria-label={tr("成员机器", "Member machines")}
              >
                <thead>
                  <tr>
                    <th scope="col">{tr("机器", "Machine")}</th>
                    <th scope="col">{tr("角色", "Role")}</th>
                    <th scope="col">{tr("状态", "Status")}</th>
                    <th scope="col" className="d-group-col-optional">
                      {tr("版本", "Version")}
                    </th>
                    <th scope="col" className="d-group-col-optional">
                      {tr("最近在线", "Last seen")}
                    </th>
                    <th scope="col" className="d-group-col-actions">
                      {tr("操作", "Action")}
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {rows.map((row) => {
                    const tone = row.presence === "online" ? "" : row.presence === "offline" ? " is-offline" : " is-unknown";
                    return (
                      <tr
                        key={row.id}
                        className={"d-group-row" + tone}
                        data-lf-overview-machine={row.id}
                        data-lf-group-member={row.id}
                        data-lf-group-member-role={row.role}
                        data-lf-group-member-presence={row.presence}
                      >
                        <th scope="row">
                          <MachineNameCell row={row} tr={tr} />
                        </th>
                        <td>{D_ROLE[row.role] ?? (row.role !== "" ? row.role : "—")}</td>
                        <td>
                          <PresenceTag presence={row.presence} />
                        </td>
                        <td className="d-group-col-optional d-group-mono">{row.version ?? "—"}</td>
                        <td
                          className="d-group-col-optional"
                          title={row.lastSeenMs !== null ? formatLocalFull(row.lastSeenMs) : undefined}
                        >
                          {lastSeenText(row, now, tr)}
                        </td>
                        <td className="d-group-col-actions">
                          <button
                            type="button"
                            className="d-group-btn is-mini"
                            data-lf-overview-open={row.id}
                            data-lf-overview-open-machine={row.id}
                            data-lf-group-open-machine={row.id}
                            aria-label={tr(`打开 ${row.name}`, `Open ${row.name}`)}
                            onClick={() => onOpenMachine(row.id)}
                          >
                            {tr("打开", "Open")}
                            <Icon name="chevron" size={12} />
                          </button>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
          <p className="d-group-table-note" data-lf-group-members-note="true">
            {fleetFailure !== null
              ? tr(
                  "Fleet 读取未完成，上面只显示本机规范成员表；在线状态可能不完整。",
                  "The Fleet read did not complete; only this machine's canonical member list is shown above, so online status may be incomplete."
                )
              : fleetLoading
                ? tr("正在读取在线状态…", "Reading online status…")
                : tr(
                    "提示：离线机器仍保留在群组里；它重新上线后会自动同步状态。",
                    "Tip: offline machines stay in the group; they sync state automatically when they come back online."
                  )}
          </p>
        </section>

        <section
          className="d-group-card is-amber d-group-pending-card"
          data-lf-group-pending-card="true"
          aria-labelledby="dgp-pending-title"
        >
          <CardHead
            icon="clock"
            id="dgp-pending-title"
            title={tr("待确认变更", "Pending changes")}
            sub={tr("管理员共同确认后才会生效。", "Admin changes take effect only after co-signing.")}
            actions={
              <Tag tone={pendingCount > 0 ? "amber" : "gray"} hook="pending-card-count">
                {pendingCount > 0 ? tr(`${pendingCount} 项`, `${pendingCount} pending`) : tr("0 项", "0")}
              </Tag>
            }
          />
          {pendingDismissed ? (
            <div className="d-group-pending-dismissed" data-lf-group-pending-dismissed="true">
              <p>
                {tr(
                  `已稍后处理 ${pendingCount} 项待确认变更；它们仍保留在列表中。`,
                  `${pendingCount} pending change${pendingCount === 1 ? " is" : "s are"} set aside for later; they remain in the list.`
                )}
              </p>
            </div>
          ) : (
            <>
              {proposalsState.loading && (
                <LoadingLine hook="overview-pending">{tr("正在读取待确认变更…", "Reading pending changes…")}</LoadingLine>
              )}
              {!proposalsState.loading && proposalsError !== null && (
                <ReadError
                  label={tr("待确认变更读取失败：", "Could not read pending changes: ")}
                  text={proposalsError}
                  onRetry={proposalsState.reload}
                  hook="overview-pending"
                  retryHook="overview-pending"
                />
              )}
              {!proposalsState.loading && !canRead && (
                <Notice tone="amber" hook="overview-pending-unread" role="status">
                  {tr(
                    "群组状态读取失败，未读取待确认变更明细；下面只显示状态摘要。",
                    "The group state read failed, so pending change details were not read; only the status summary is shown."
                  )}
                </Notice>
              )}
              {!proposalsState.loading && pendingItems.length > 0 && (
                <ul className="d-group-pending-list" data-lf-group-pending-list="true">
                  {pendingItems.map((item) => (
                    <OverviewPendingItem key={item.key} item={item} status={status} tr={tr} now={now} />
                  ))}
                </ul>
              )}
              {!proposalsState.loading && pendingItems.length === 0 && pendingCount === 0 && proposalsError === null && canRead && (
                <div className="d-group-empty is-compact" data-lf-group-pending-empty="true">
                  <p className="d-group-empty-title">{tr("当前没有待确认变更", "No pending changes")}</p>
                  <p className="d-group-empty-text">
                    {tr("需要共同签署的管理员操作会出现在这里。", "Admin actions that need co-signing appear here.")}
                  </p>
                </div>
              )}
              {!proposalsState.loading && pendingItems.length === 0 && pendingCount > 0 && (
                <p className="d-group-table-note" data-lf-group-pending-count-only="true">
                  {tr(
                    `状态报告有 ${pendingCount} 项待确认变更，但明细未在此列出；请在「群组管理」中查看。`,
                    `The status reports ${pendingCount} pending change(s), but their details were not listed here; view them in Group management.`
                  )}
                </p>
              )}
              {!proposalsState.loading && pendingItems.length > 0 && pendingCount > pendingItems.length && (
                <p className="d-group-table-note">
                  {tr(
                    `另有 ${pendingCount - pendingItems.length} 项待确认变更未在此列出；请在「群组管理」中查看。`,
                    `${pendingCount - pendingItems.length} more pending change(s) are not listed here; view them in Group management.`
                  )}
                </p>
              )}
            </>
          )}
          {pendingCount > 0 && (
            <div className="d-group-card-foot is-pending">
              {isAdmin ? (
                <>
                  <button
                    type="button"
                    className="d-group-btn primary"
                    data-lf-group-pending-review="true"
                    data-lf-group-pending-open="true"
                    onClick={onOpenProposals}
                  >
                    {tr("查看并确认", "Review & confirm")}
                  </button>
                  {pendingDismissed ? (
                    <button
                      type="button"
                      className="d-group-btn"
                      data-lf-group-pending-restore="true"
                      onClick={() => setPendingDismissed(false)}
                    >
                      {tr("显示", "Show")}
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="d-group-btn"
                      data-lf-group-pending-later="true"
                      data-lf-group-pending-dismiss="true"
                      onClick={() => setPendingDismissed(true)}
                    >
                      {tr("稍后处理", "Later")}
                    </button>
                  )}
                </>
              ) : (
                <span className="d-group-foot-text" data-lf-group-pending-readonly="true">
                  {tr("只有管理员可以共同确认；这里只显示进度。", "Only admins can co-sign; progress is shown here read-only.")}
                </span>
              )}
            </div>
          )}
        </section>

        <section
          className="d-group-card"
          data-lf-group-recent-activity="true"
          data-lf-group-recent="true"
          aria-labelledby="dgp-recent-title"
        >
          <CardHead
            icon="activity"
            id="dgp-recent-title"
            title={tr("最近活动", "Recent activity")}
            sub={tr("来自可达机器的群组活动；不是完整记录。", "Group activity from reachable machines; not a complete record.")}
            actions={
              <button
                type="button"
                className="d-group-btn is-mini"
                data-lf-group-all-activity="true"
                data-lf-group-recent-all="true"
                onClick={onOpenActivity}
              >
                {tr("全部活动", "All activity")}
                <Icon name="arrow" size={12} />
              </button>
            }
          />
          {auditError !== null && (
            <ReadError
              label={tr("最近活动读取失败：", "Could not read recent activity: ")}
              text={auditError}
              onRetry={auditState.reload}
              hook="recent-activity"
              retryHook="recent-audit"
            />
          )}
          {!canRead && (
            <Notice tone="amber" hook="recent-unread" role="status">
              {tr("群组状态读取失败，未读取最近活动。", "The group state read failed, so recent activity was not read.")}
            </Notice>
          )}
          {canRead && auditState.loading && audit === null && (
            <LoadingLine hook="recent-activity">{tr("正在读取最近活动…", "Reading recent activity…")}</LoadingLine>
          )}
          {audit !== null && recentViews.length === 0 && (
            <div className="d-group-empty is-compact" data-lf-group-recent-empty="true">
              <p className="d-group-empty-title">{tr("最近没有群组活动", "No recent group activity")}</p>
              <p className="d-group-empty-text">
                {tr("来自可达机器的活动会显示在这里。", "Activity from reachable machines appears here.")}
              </p>
            </div>
          )}
          {recentViews.length > 0 && (
            <ul className="d-group-timeline" data-lf-group-recent-list="true">
              {recentViews.map((view) => (
                <ActivityRowItem key={view.key} view={view} hook="recent" />
              ))}
            </ul>
          )}
          {audit !== null && (audit.unreachable.length > 0 || audit.partial) && (
            <p className="d-group-table-note" data-lf-group-recent-partial="true">
              {audit.unreachable.length > 0
                ? tr(
                    `未应答的机器：${audit.unreachable.map((entry) => entry.name || entry.id.slice(0, 12)).join("、")}。它们的活动可能缺失。`,
                    `Machines that did not answer: ${audit.unreachable.map((entry) => entry.name || entry.id.slice(0, 12)).join(", ")}. Their activity may be missing.`
                  )
                : tr("部分机器未应答，记录可能不完整。", "Some machines did not answer; the record may be incomplete.")}
            </p>
          )}
          {audit !== null && recentViews.length > 0 && (
            <p className="d-group-table-note">
              {tr(
                `来自 ${auditReachable} 台可达机器 · 只显示最近 ${recentViews.length} 条`,
                `From ${auditReachable} reachable machine${auditReachable === 1 ? "" : "s"} · showing the latest ${recentViews.length}`
              )}
            </p>
          )}
        </section>

        <section className="d-group-card" data-lf-group-info="true" aria-labelledby="dgp-info-title">
          <CardHead
            icon="shield"
            id="dgp-info-title"
            title={tr("群组信息", "Group information")}
            sub={tr("这个群组的身份与恢复设置。", "This group's identity and recovery settings.")}
          />
          <dl className="d-group-kv">
            <div>
              <dt>{tr("群组名称", "Group name")}</dt>
              <dd data-lf-group-name="true" data-lf-group-info-name="true">
                {groupName}
              </dd>
            </div>
            <div>
              <dt>{tr("群组 ID", "Group ID")}</dt>
              <dd>
                <code
                  className="d-group-code is-inline"
                  data-lf-group-id="true"
                  data-lf-group-info-id="true"
                  title={groupId ?? undefined}
                >
                  {groupId ?? "—"}
                </code>
              </dd>
            </div>
            <div>
              <dt>{tr("状态", "Status")}</dt>
              <dd data-lf-group-sync="true" data-lf-group-info-sync="true">
                <span className="d-group-sync">{D_SYNC[status.sync.state] ?? status.sync.state}</span>
                {status.tokenEpoch !== null && <span className="d-group-tag is-gray">{`epoch ${status.tokenEpoch}`}</span>}
                {view.outOfSync && <span className="d-group-tag is-amber">{tr("待同步", "Pending sync")}</span>}
              </dd>
            </div>
            <div>
              <dt>{tr("成员", "Members")}</dt>
              <dd data-lf-group-info-members="true">
                {tr(
                  `${status.members.length} 台 · ${status.admins.length} 位管理员`,
                  `${status.members.length} machine${status.members.length === 1 ? "" : "s"} · ${status.admins.length} admin${status.admins.length === 1 ? "" : "s"}`
                )}
              </dd>
            </div>
            <div>
              <dt>{tr("恢复锚点", "Recovery anchor")}</dt>
              <dd data-lf-group-anchor-line="true" data-lf-group-info-anchor="true">
                {status.anchor.configured ? (
                  <>
                    <span className="d-group-tag is-green">{tr("已配置", "Configured")}</span>{" "}
                    {status.anchor.fingerprint !== null ? (
                      <code className="d-group-code is-inline" data-lf-group-anchor-fingerprint="true">
                        {status.anchor.fingerprint}
                      </code>
                    ) : (
                      <span className="d-group-muted">{tr("无指纹", "No fingerprint")}</span>
                    )}
                  </>
                ) : (
                  <span className="d-group-tag is-amber">{tr("未配置", "Not configured")}</span>
                )}
              </dd>
            </div>
          </dl>
          {view.outOfSync && (
            <Notice tone="amber" hook="out-of-sync" role="status" flag="out-of-sync">
              {tr(
                "群组状态待同步：本页显示本机已合并的状态，其他机器的更新可能尚未到达。",
                "The group state is pending sync: this page shows the state this machine has merged; newer state from other machines may not have arrived yet."
              )}
            </Notice>
          )}
          {recoveryNeeded && (
            <Notice
              tone="amber"
              hook="recovery-needed"
              role="alert"
              flag={adminConflict !== null ? "admin-conflict" : "recovery-needed"}
            >
              <span>
                {adminConflict !== null
                  ? tr(
                      "管理员变更冲突：两项有效变更互相冲突，群组保持上一状态；只有锚点签名的恢复可以解除。",
                      "Admin change conflict: two valid changes conflict, so the group stays at its previous state; only an anchor-signed recovery resolves it."
                    )
                  : tr(
                      "群组需要锚点签名的恢复；恢复完成前管理员变更暂停。",
                      "The group needs an anchor-signed recovery; admin changes are paused until it completes."
                    )}
              </span>
              <button
                type="button"
                className="d-group-btn is-mini"
                data-lf-group-open-recovery="true"
                onClick={onOpenRecovery}
              >
                {tr("打开恢复", "Open recovery")}
              </button>
            </Notice>
          )}
          <p className="d-group-info-note" data-lf-group-anchor-note="true">
            {status.anchor.configured
              ? tr(
                  "移除管理员或离开群组需要离线保存的恢复锚点；日常变更由管理员共同确认。",
                  "Removing an admin or leaving the group needs the offline recovery anchor; routine changes are co-signed by admins."
                )
              : tr(
                  "恢复锚点未配置：需要锚点签名的管理员变更与恢复无法完成。请联系管理员在「群组管理」中配置离线锚点公钥。",
                  "The recovery anchor is not configured: admin changes and recovery that need an anchor signature cannot complete. Ask an admin to configure the offline anchor public key in Group management."
                )}
          </p>
          <div className="d-group-card-foot">
            <span className="d-group-foot-text">
              {tr("邀请机器、管理员与恢复设置", "Invites, admins and recovery settings")}
            </span>
            <button
              type="button"
              className="d-group-btn"
              data-lf-group-info-manage="true"
              onClick={onOpenGroupPanel}
            >
              {tr("群组管理", "Group management")}
            </button>
          </div>
        </section>
      </div>
    </div>
  );
}

export function DGroupOverview(props: DGroupCommonProps): JSX.Element {
  if (props.status === null) return <GroupPageLoading page="overview" />;
  return <OverviewBody {...props} status={props.status} />;
}

// ── 群组 · 机器 ───────────────────────────────────────────────────────────────────────────────

function MachinesPendingRow(props: {
  item: PendingChangeItem;
  status: HostlessStatus;
  tr: Tr;
  now: number;
}): JSX.Element {
  const { item, status, tr, now } = props;
  const initiator = pendingChangeInitiator(item, status, tr);
  const progress =
    item.required > 0
      ? tr(`${item.collected} / ${item.required} 已确认`, `${item.collected} / ${item.required} confirmed`)
      : item.needsMyAcceptance
        ? tr("等待这台机器接受", "Waiting for this machine to accept")
        : tr("等待确认", "Awaiting confirmation");
  return (
    <li
      className="d-group-pending-row"
      data-lf-group-pending-item={item.key}
      data-lf-group-cosign-item={item.key}
      data-lf-group-pending-kind={item.kind}
      data-lf-group-pending-state={item.state}
    >
      <span className="d-group-pending-dot" aria-hidden="true" />
      <div className="d-group-pending-row-main">
        <div className="d-group-pending-row-title">{pendingChangeTitle(item, tr)}</div>
        <div className="d-group-pending-row-meta">
          <span>{tr(`发起人 ${initiator}`, `Opened by ${initiator}`)}</span>
          <span>{progress}</span>
          {item.missing > 0 && (
            <span>{tr(`还需 ${item.missing} 位管理员`, `${item.missing} more admin${item.missing === 1 ? "" : "s"} needed`)}</span>
          )}
          {item.createdMs !== null && (
            <span title={formatLocalFull(item.createdMs)}>{relativeTime(item.createdMs, now, tr)}</span>
          )}
          {item.expiresMs !== null && (
            <span>{tr(`过期 ${formatMoment(item.expiresMs)}`, `expires ${formatMoment(item.expiresMs)}`)}</span>
          )}
        </div>
      </div>
      {item.required > 0 && (
        <span className="d-group-pending-frac" aria-hidden="true">
          {item.collected}/{item.required}
        </span>
      )}
    </li>
  );
}

function inviterExpiry(invite: { expiresMs: number | null }, tr: Tr): string {
  return invite.expiresMs !== null
    ? tr(`过期 ${formatMoment(invite.expiresMs)}`, `expires ${formatMoment(invite.expiresMs)}`)
    : tr("过期时间未知", "expiry unknown");
}

function InviteCard(props: {
  status: HostlessStatus;
  canRead: boolean;
  isAdmin: boolean;
  read: HostlessRead<GroupInvitesPage> | null;
  loading: boolean;
  reload: () => void;
  copyState: { kind: "machine" | "invite-link" | "invite-code"; target: string; ok: boolean; label: string } | null;
  onCopy: (kind: "invite-link" | "invite-code", value: string, label: string) => void;
  copyNotice: string;
  onOpenAddMachine: () => void;
  onOpenGroupPanel: () => void;
}): JSX.Element {
  const { status, canRead, isAdmin, read, loading, reload, copyState, onCopy, copyNotice } = props;
  const tr = useTr();
  const page = read !== null && read.kind === "ok" ? read.value : null;
  const error = !loading && read !== null && read.kind !== "ok" ? dFailureText(read) : null;
  const reissue =
    status.inviteReissueRequired ||
    (page !== null && page.list.reissueRequired) ||
    (page !== null && page.list.cleared !== null && page.liveCount === 0);
  const cleared = page !== null && page.list.cleared !== null;
  const linkInfo = page?.link ?? null;
  const copiedLink = copyState?.kind === "invite-link" && copyState.ok;
  const copiedCode = copyState?.kind === "invite-code" && copyState.ok;
  return (
    <section
      className="d-group-card d-group-invite-card"
      data-lf-group-invites="true"
      data-lf-group-invite="true"
      aria-labelledby="dgm-invite-title"
    >
      <CardHead
        icon="link"
        id="dgm-invite-title"
        title={tr("邀请与加入", "Invites & joining")}
        sub={tr(
          "邀请链接或一次性邀请码由管理员生成，在对方机器接受后才会出现。",
          "Invite links and one-time codes are created by admins; the machine appears once it accepts."
        )}
      />
      {!isAdmin ? (
        <div className="d-group-gate" data-lf-group-invites-gated="true">
          <Icon name="lock" size={15} />
          <div>
            <p>
              {tr(
                "只有管理员可以查看邀请链接、创建或撤销邀请。需要加入新机器时，请联系管理员。",
                "Only admins can view invite links and create or revoke invites. Contact an admin to add a new machine."
              )}
            </p>
            <p className="d-group-gate-sub">
              {status.invites.live > 0
                ? tr(
                    `当前有 ${status.invites.live} 个有效邀请；邀请链接与邀请码只对管理员显示。`,
                    `${status.invites.live} live invite${status.invites.live === 1 ? " exists" : "s exist"}; links and codes are shown to admins only.`
                  )
                : tr("当前没有有效邀请。", "No live invites right now.")}
            </p>
          </div>
        </div>
      ) : (
        <>
          {reissue && (
            <Notice tone="amber" hook="invite-reissue" role="status" flag="invite-reissue">
              {cleared && page !== null && page.list.cleared !== null
                ? tr("邀请已被管理员变更清空，旧邀请不再有效；请重新签发。", "An admin change cleared outstanding invites; old invites no longer work. Issue a new one.")
                : tr(
                    "管理员变更或令牌世代更新后，旧邀请已失效；请重新签发邀请。",
                    "After an admin change or token epoch update, old invites are no longer valid; issue a new invite."
                  )}
            </Notice>
          )}
          {loading && page === null && (
            <LoadingLine hook="invites">{tr("正在读取邀请…", "Reading invites…")}</LoadingLine>
          )}
          {error !== null && (
            <ReadError
              label={tr("邀请读取失败：", "Could not read invites: ")}
              text={error}
              onRetry={reload}
              hook="invites"
              retryHook="invites"
            />
          )}
          {!canRead && page === null && !loading && (
            <Notice tone="amber" hook="invites-unread" role="status">
              {tr(
                "群组状态读取失败，未读取邀请明细。请使用页面顶部提示中的「重试」重新读取群组状态。",
                "The group state read failed, so invite details were not read. Use Retry in the page-level notice to read the group state again."
              )}
            </Notice>
          )}
          {page !== null && page.liveCount === 0 && page.live.length === 0 && (
            <>
              <p className="d-group-empty is-compact" data-lf-group-invites-empty="true" data-lf-group-invite-empty="true">
                {tr("当前没有有效邀请", "No live invites right now")}
              </p>
              <p className="d-group-table-note">
                {tr(
                  "生成邀请后把链接或一次性邀请码交给要加入的机器。生成、撤销与过期时间在「群组管理」中操作。",
                  "After creating an invite, give the link or one-time code to the machine that should join. Create, revoke and expiry settings live in Group management."
                )}
              </p>
              <div className="d-group-invite-empty-actions">
                <button
                  type="button"
                  className="d-group-btn"
                  data-lf-group-invite-create="true"
                  onClick={props.onOpenAddMachine}
                >
                  {tr("生成邀请", "Create invite")}
                </button>
              </div>
            </>
          )}
          {page !== null && (page.liveCount > 0 || page.live.length > 0) && linkInfo !== null && (
            <div className="d-group-invite-live" data-lf-group-invite-live={linkInfo.invite.id}>
              {linkInfo.uri !== null && (
                <div className="d-group-invite-field">
                  <span className="d-group-field-label">{tr("邀请链接", "Invite link")}</span>
                  <div className="d-group-code-row">
                    <code className="d-group-code is-wrap" data-lf-group-invite-link="true" title={linkInfo.uri}>
                      {linkInfo.uri}
                    </code>
                    <button
                      type="button"
                      className="d-group-btn is-mini"
                      data-lf-group-invite-copy="true"
                      onClick={() => {
                        if (linkInfo.uri !== null) onCopy("invite-link", linkInfo.uri, linkInfo.invite.id);
                      }}
                    >
                      {copiedLink ? tr("已复制", "Copied") : tr("复制邀请", "Copy invite")}
                    </button>
                  </div>
                </div>
              )}
              {linkInfo.code !== null && (
                <div className="d-group-invite-field">
                  <span className="d-group-field-label">{tr("一次性邀请码", "One-time invite code")}</span>
                  <div className="d-group-code-row">
                    <code className="d-group-code is-wrap" data-lf-group-invite-code="true">
                      {linkInfo.code}
                    </code>
                    <button
                      type="button"
                      className="d-group-btn is-mini"
                      data-lf-group-invite-copy-code="true"
                      onClick={() => {
                        if (linkInfo.code !== null) onCopy("invite-code", linkInfo.code, linkInfo.invite.id);
                      }}
                    >
                      {copiedCode ? tr("已复制", "Copied") : tr("复制邀请码", "Copy invite code")}
                    </button>
                  </div>
                </div>
              )}
              {linkInfo.code === null && (
                <p className="d-group-table-note" data-lf-group-invite-nocode="true">
                  {tr(
                    "这个邀请由其他管理员签发，本机不显示邀请链接与邀请码；请让签发它的管理员复制，或在「群组管理」中撤销后重新签发。",
                    "Another admin issued this invite, so its link and code are not shown on this machine; ask the admin who issued it to copy them, or revoke and reissue it in Group management."
                  )}
                </p>
              )}
              {linkInfo.code !== null && linkInfo.uri === null && (
                <p className="d-group-table-note" data-lf-group-invite-nouri="true">
                  {tr(
                    "未取得该邀请的引导地址（hints），只能复制一次性邀请码。",
                    "The invite's bootstrap hints were not returned, so only the one-time code can be copied."
                  )}
                </p>
              )}
              <p className="d-group-invite-meta" data-lf-group-invite-meta="true">
                <span>{tr(`邀请 ${shortId(linkInfo.invite.id)}`, `Invite ${shortId(linkInfo.invite.id)}`)}</span>
                {" · "}
                <span data-lf-group-invite-expiry="true">{inviterExpiry(linkInfo.invite, tr)}</span>
                {" · "}
                <span>
                  {linkInfo.invite.bound
                    ? tr("已绑定目标机器", "bound to a target machine")
                    : tr("未绑定目标机器", "not bound to a target machine")}
                </span>
                {page.liveCount > 1 && (
                  <span>
                    {" · "}
                    {tr(
                      `共 ${page.liveCount} 个有效邀请，此处列出其中一个；其余在「群组管理」中查看`,
                      `${page.liveCount} live invites; one is shown here, the rest are in Group management`
                    )}
                  </span>
                )}
              </p>
            </div>
          )}
          {page !== null && (page.liveCount > 0 || page.live.length > 0) && linkInfo === null && (
            <p className="d-group-table-note" data-lf-group-invite-nocode="true">
              {tr(
                `当前有 ${page.liveCount} 个有效邀请，但未取得邀请明细；请在「群组管理」中查看。`,
                `${page.liveCount} live invite(s) exist, but their details were not returned; view them in Group management.`
              )}
            </p>
          )}
          <span
            className="d-group-copy-feedback"
            role="status"
            aria-live="polite"
            data-lf-group-invite-copy-status="true"
            data-lf-group-copy-feedback="true"
          >
            {copyNotice}
          </span>
          <div className="d-group-note-box" data-lf-group-invite-note="true">
            <Icon name="info" size={14} />
            <span>
              {tr(
                "邀请是一次性的，并有过期时间；撤销后不能使用。生成、撤销与过期时间在「群组管理」中操作。",
                "Invites are one-time and expire; once revoked they cannot be used. Create, revoke and expiry settings live in Group management."
              )}
            </span>
          </div>
        </>
      )}
      <div className="d-group-card-foot">
        <span className="d-group-foot-text">{tr("邀请新机器或管理邀请", "Invite a new machine or manage invites")}</span>
        <button
          type="button"
          className="d-group-btn"
          data-lf-group-invites-manage="true"
          data-lf-group-invite-manage="true"
          data-lf-group-invite-panel="true"
          onClick={props.onOpenGroupPanel}
        >
          {tr("群组管理", "Group management")}
        </button>
      </div>
    </section>
  );
}

function recoveryReasonText(reason: string | null, tr: Tr): string {
  switch (reason) {
    case "admin_conflict":
      return tr(
        "管理员变更冲突：两项有效变更互相冲突，群组保持上一状态；只有锚点签名的恢复可以解除。",
        "Admin change conflict: two valid changes conflict, so the group stays at its previous state; only an anchor-signed recovery resolves it."
      );
    case "anchor_required":
      return tr("这项管理员变更需要离线锚点私钥签名。", "This admin change needs a signature from the offline recovery anchor.");
    case "lost_admin":
      return tr("管理员缺失：需要锚点签名的恢复才能继续。", "The admins are lost: an anchor-signed recovery is needed to continue.");
    default:
      return tr(
        "群组需要锚点签名的恢复后才能继续管理员变更。",
        "The group needs an anchor-signed recovery before admin changes can continue."
      );
  }
}

function recoveryUiState(args: {
  canRead: boolean;
  loading: boolean;
  error: string | null;
  recovery: HostlessRecoveryView | null;
  recoveryNeeded: boolean;
  pending: HostlessStatus["recovery"]["pending"];
  anchorConfigured: boolean;
}): "loading" | "error" | "unknown" | "needed" | "pending" | "unconfigured" | "ready" {
  if (!args.canRead) return "unknown";
  if (args.loading && args.recovery === null) return "loading";
  if (args.error !== null && args.recovery === null) return "error";
  if (args.recoveryNeeded) return "needed";
  if (args.pending !== null) return "pending";
  if (!args.anchorConfigured) return "unconfigured";
  if (args.recovery !== null) return "ready";
  return "unknown";
}

function CoSignCard(props: {
  status: HostlessStatus;
  view: DGroupCommonProps["view"];
  canRead: boolean;
  isAdmin: boolean;
  proposals: { read: HostlessRead<HostlessProposals> | null; loading: boolean; reload: () => void };
  recovery: { read: HostlessRead<HostlessRecoveryView> | null; loading: boolean; reload: () => void };
  now: number;
  onOpenProposals: () => void;
  onOpenRecovery: () => void;
  onOpenGroupPanel: () => void;
}): JSX.Element {
  const { status, view, canRead, isAdmin, proposals: proposalsState, recovery: recoveryState, now } = props;
  const tr = useTr();
  const proposals = proposalsState.read?.kind === "ok" ? proposalsState.read.value : null;
  const proposalsError =
    !proposalsState.loading && proposalsState.read !== null && proposalsState.read.kind !== "ok"
      ? dFailureText(proposalsState.read)
      : null;
  const pendingItems = useMemo(
    () => pendingChangeItems(status, proposals, status.members.find((member) => member.isSelf)?.name ?? "—"),
    [status, proposals]
  );
  const pendingCount = Math.max(groupPendingCount(status), pendingItems.length);

  const recovery = recoveryState.read?.kind === "ok" ? recoveryState.read.value : null;
  const recoveryError =
    !recoveryState.loading && recoveryState.read !== null && recoveryState.read.kind !== "ok"
      ? dFailureText(recoveryState.read)
      : null;
  const anchor = recovery?.anchor ?? status.anchor;
  const recoveryNeeded = (recovery?.needed ?? false) || view.recoveryNeeded || status.recovery.needed;
  const adminConflict = recovery?.conflict ?? view.adminConflict ?? status.sync.adminConflict ?? null;
  const pendingRecovery = recovery?.pending ?? status.recovery.pending;
  const recoveryReason = recovery?.reason ?? view.recoveryReason ?? status.recovery.reason;
  const recoveryUi = recoveryUiState({
    canRead,
    loading: recoveryState.loading,
    error: recoveryError,
    recovery,
    recoveryNeeded,
    pending: pendingRecovery,
    anchorConfigured: anchor.configured
  });
  const recoveryBadge =
    recoveryUi === "ready" ? (
      <Tag tone="green">{tr("就绪", "Ready")}</Tag>
    ) : recoveryUi === "needed" ? (
      <Tag tone="amber">{tr("需要恢复", "Recovery needed")}</Tag>
    ) : recoveryUi === "pending" ? (
      <Tag tone="amber">{tr("等待接受", "Awaiting acceptance")}</Tag>
    ) : recoveryUi === "unconfigured" ? (
      <Tag tone="amber">{tr("未配置", "Not configured")}</Tag>
    ) : recoveryUi === "loading" ? (
      <Tag tone="gray">{tr("读取中", "Reading")}</Tag>
    ) : recoveryUi === "error" ? (
      <Tag tone="red">{tr("读取失败", "Read failed")}</Tag>
    ) : (
      <Tag tone="gray">{tr("未读取", "Not read")}</Tag>
    );
  const pendingAcceptanceNames = pendingRecovery?.missingAcceptance.map((entry) => entry.name || shortId(entry.id)) ?? [];

  return (
    <section
      className="d-group-card d-group-cosign-card"
      data-lf-group-cosign="true"
      aria-labelledby="dgm-cosign-title"
    >
      <CardHead
        icon="shield"
        id="dgm-cosign-title"
        title={tr("管理员共同确认", "Admin co-signing")}
        sub={tr(
          "变更由管理员共同确认；移除管理员或离开群组还需要恢复锚点。",
          "Changes are co-signed by admins; removing an admin or leaving the group also needs the recovery anchor."
        )}
      />
      {!isAdmin && (
        <div className="d-group-gate" data-lf-group-gated-note="true">
          <Icon name="lock" size={15} />
          <div>
            <p>
              {tr(
                "只有管理员可以共同签署或发起恢复；本页只读显示进度与状态。需要这台机器接受的变更可在群组管理的待处理变更中处理。",
                "Only admins can co-sign or start recovery; progress and state are shown here read-only. Changes that need this machine's acceptance can be handled under Pending changes in Group management."
              )}
            </p>
          </div>
        </div>
      )}

      <div className="d-group-cosign-section" data-lf-group-pending-section="true">
        <div className="d-group-subhead">
          <h3>{tr("待确认变更", "Pending changes")}</h3>
          <div className="d-group-subhead-side">
            <span className="d-group-subhead-count" data-lf-group-pending-count="true">
              {pendingCount > 0
                ? tr(`${pendingCount} 项变更等待确认`, `${pendingCount} pending change${pendingCount === 1 ? "" : "s"}`)
                : tr("无待确认变更", "No pending changes")}
            </span>
            {pendingCount > 0 && (
              <button
                type="button"
                className="d-group-btn is-mini"
                data-lf-group-pending-view="true"
                data-lf-group-cosign-open="true"
                onClick={props.onOpenProposals}
              >
                {tr("查看", "View")}
              </button>
            )}
          </div>
        </div>
        {proposalsState.loading && (
          <LoadingLine hook="machines-pending">{tr("正在读取待确认变更…", "Reading pending changes…")}</LoadingLine>
        )}
        {!proposalsState.loading && proposalsError !== null && (
          <ReadError
            label={tr("待确认变更读取失败：", "Could not read pending changes: ")}
            text={proposalsError}
            onRetry={proposalsState.reload}
            hook="machines-pending"
            retryHook="machines-pending"
          />
        )}
        {!proposalsState.loading && !canRead && (
          <Notice tone="amber" hook="machines-pending-unread" role="status">
            {tr(
              "群组状态读取失败，未读取待确认变更明细。",
              "The group state read failed, so pending change details were not read."
            )}
          </Notice>
        )}
        {!proposalsState.loading && pendingItems.length > 0 && (
          <ul className="d-group-pending-list" data-lf-group-pending-list="true" data-lf-group-cosign-list="true">
            {pendingItems.map((item) => (
              <MachinesPendingRow key={item.key} item={item} status={status} tr={tr} now={now} />
            ))}
          </ul>
        )}
        {!proposalsState.loading && pendingItems.length === 0 && pendingCount === 0 && proposalsError === null && canRead && (
          <p className="d-group-subempty" data-lf-group-pending-empty="true" data-lf-group-cosign-empty="true">
            {tr("当前没有待确认变更。", "No pending changes.")}
          </p>
        )}
        {!proposalsState.loading && pendingItems.length === 0 && pendingCount > 0 && (
          <p className="d-group-table-note" data-lf-group-pending-count-only="true">
            {tr(
              `状态报告有 ${pendingCount} 项待确认变更，但明细未在此列出；请在「群组管理」的待处理变更中查看。`,
              `The status reports ${pendingCount} pending change(s), but their details were not listed here; view them under Pending changes in Group management.`
            )}
          </p>
        )}
        {!proposalsState.loading && pendingItems.length > 0 && pendingCount > pendingItems.length && (
          <p className="d-group-table-note">
            {tr(
              `另有 ${pendingCount - pendingItems.length} 项待确认变更未在此列出；请在「群组管理」中查看。`,
              `${pendingCount - pendingItems.length} more pending change(s) are not listed here; view them in Group management.`
            )}
          </p>
        )}
      </div>

      <div
        className="d-group-cosign-section d-group-recovery"
        data-lf-group-recovery="true"
        data-lf-group-recovery-state={recoveryUi}
      >
        <div className="d-group-subhead">
          <h3>
            {anchor.configured
              ? tr("恢复锚点 · 已配置", "Recovery anchor · configured")
              : tr("恢复锚点 · 未配置", "Recovery anchor · not configured")}
          </h3>
          <div className="d-group-subhead-side">
            {recoveryBadge}
            <button
              type="button"
              className="d-group-btn is-mini"
              data-lf-group-recovery-view="true"
              data-lf-group-recovery-open="true"
              onClick={props.onOpenRecovery}
            >
              {tr("查看", "View")}
            </button>
          </div>
        </div>
        {recoveryState.loading && recovery === null && (
          <LoadingLine hook="recovery">{tr("正在读取恢复状态…", "Reading recovery state…")}</LoadingLine>
        )}
        {recoveryError !== null && (
          <ReadError
            label={tr("恢复状态读取失败：", "Could not read recovery state: ")}
            text={recoveryError}
            onRetry={recoveryState.reload}
            hook="recovery"
            retryHook="recovery"
          />
        )}
        {!canRead && recovery === null && (
          <Notice tone="amber" hook="recovery-unread" role="status">
            {tr(
              "群组状态读取失败，未读取恢复状态；下面只显示本机缓存。",
              "The group state read failed, so the recovery state was not read; only this machine's cache is shown below."
            )}
          </Notice>
        )}
        {recoveryUi === "ready" && (
          <div className="d-group-recovery-line" data-lf-group-recovery-ready="true">
            <Icon name="anchor" size={14} />
            {anchor.configured ? (
              <span>
                {anchor.fingerprint !== null ? (
                  <code
                    className="d-group-code is-inline"
                    data-lf-group-anchor-fingerprint="true"
                    data-lf-group-recovery-fingerprint="true"
                  >
                    {anchor.fingerprint}
                  </code>
                ) : (
                  tr("无指纹", "No fingerprint")
                )}
                {" · "}
                {tr("离线保存", "kept offline")}
              </span>
            ) : (
              <span>{tr("未配置：请管理员用离线锚点公钥完成配置。", "Not configured: an admin configures it from the offline anchor public key.")}</span>
            )}
          </div>
        )}
        {recoveryUi === "needed" && (
          <div className="d-group-recovery-line is-amber" data-lf-group-recovery-reason="true">
            <Icon name="alert" size={14} />
            <span>
              {recoveryReasonText(recoveryReason, tr)}
              {adminConflict !== null && recoveryReason !== "admin_conflict"
                ? tr(
                    " 当前存在两项冲突的管理员变更，群组保持上一状态。",
                    " Two admin changes currently conflict, so the group stays at its previous state."
                  )
                : ""}
            </span>
          </div>
        )}
        {recoveryUi === "pending" && pendingRecovery !== null && (
          <div className="d-group-recovery-line is-amber" data-lf-group-recovery-pending="true">
            <Icon name="clock" size={14} />
            <span>
              {tr("恢复变更等待接受", "Recovery change awaiting acceptance")}
              {pendingRecovery.needsMyAcceptance ? tr("（等待这台机器）", " (this machine)") : ""}
              {pendingAcceptanceNames.length > 0
                ? tr(`：等待 ${pendingAcceptanceNames.join("、")}`, `: waiting for ${pendingAcceptanceNames.join(", ")}`)
                : ""}
              {pendingRecovery.state !== "" ? ` · ${pendingRecovery.state}` : ""}
            </span>
          </div>
        )}
        {recoveryUi === "unconfigured" && (
          <div className="d-group-recovery-line is-amber" data-lf-group-recovery-unconfigured="true">
            <Icon name="alert" size={14} />
            <span>
              {tr(
                "恢复锚点未配置：需要锚点签名的管理员变更与恢复无法完成。请联系管理员在「群组管理」中配置离线锚点公钥。",
                "The recovery anchor is not configured: admin changes and recovery that need an anchor signature cannot complete. Ask an admin to configure the offline anchor public key in Group management."
              )}
            </span>
          </div>
        )}
        {(recoveryUi === "error" || recoveryUi === "unknown") && (
          <p className="d-group-recovery-line" data-lf-group-recovery-fallback="true">
            <Icon name="anchor" size={14} />
            <span>
              {tr(
                `本机缓存：恢复锚点${anchor.configured ? "已配置" : "未配置"}${recoveryNeeded ? "，需要恢复" : ""}${pendingRecovery !== null ? "，恢复待接受" : ""}。`,
                `Local cache: recovery anchor ${anchor.configured ? "configured" : "not configured"}${recoveryNeeded ? ", recovery needed" : ""}${pendingRecovery !== null ? ", recovery awaiting acceptance" : ""}.`
              )}
            </span>
          </p>
        )}
        <div className="d-group-note-box" data-lf-group-recovery-note="true">
          <Icon name="lock" size={14} />
          <span>
            {tr(
              "恢复锚点的私钥从不存放在运行时机器上；更换恢复锚点需要当前锚点签名。",
              "The recovery anchor's private key is never stored on a runtime machine; replacing the anchor needs a signature from the current anchor."
            )}
          </span>
        </div>
      </div>
      <div className="d-group-card-foot">
        <span className="d-group-foot-text">
          {tr("管理员、恢复与离开群组", "Admins, recovery and leaving the group")}
        </span>
        <button
          type="button"
          className="d-group-btn"
          data-lf-group-cosign-manage="true"
          data-lf-group-machines-manage="true"
          onClick={props.onOpenGroupPanel}
        >
          {tr("群组管理", "Group management")}
        </button>
      </div>
    </section>
  );
}

function MachinesBody(props: DGroupCommonProps & { status: HostlessStatus }): JSX.Element {
  const {
    status,
    view,
    thisId,
    fleetRead,
    fetchFn,
    onRetryFleet,
    onOpenMachine,
    onOpenAddMachine,
    onOpenProposals,
    onOpenRecovery,
    onOpenGroupPanel
  } = props;
  const tr = useTr();
  const now = Date.now();
  const canRead = view.canReadFleet;
  const isAdmin = status.role === "admin";
  const fleet = fleetRead !== null && fleetRead.kind === "ok" ? fleetRead.value : null;
  const fleetFailure = fleetRead !== null && fleetRead.kind !== "ok" ? fleetRead : null;
  const fleetLoading = canRead && fleetRead === null;
  const rows = useMemo(() => groupMemberRows(status, fleet, thisId), [status, fleet, thisId]);
  const counts = useMemo(() => groupFleetCounts(rows), [rows]);
  const groupId = status.group?.id ?? null;

  const [menuFor, setMenuFor] = useState<string | null>(null);
  const menuForRef = useRef<string | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const triggerRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const [copyState, setCopyState] = useState<{
    kind: "machine" | "invite-link" | "invite-code";
    target: string;
    ok: boolean;
    label: string;
  } | null>(null);

  const setMenu = useCallback((id: string | null) => {
    menuForRef.current = id;
    setMenuFor(id);
  }, []);
  const closeMenu = useCallback((restoreFocus = false) => {
    const current = menuForRef.current;
    if (current !== null && restoreFocus) {
      const trigger = triggerRefs.current[current];
      if (trigger !== undefined && trigger !== null) trigger.focus();
    }
    menuForRef.current = null;
    setMenuFor(null);
  }, []);

  useEffect(() => {
    if (menuFor === null) return;
    const first = menuRef.current?.querySelector<HTMLButtonElement>('[role="menuitem"]');
    if (first !== undefined && first !== null) first.focus();
    const onPointerDown = (event: MouseEvent) => {
      const target = event.target instanceof Element ? event.target : null;
      if (target !== null && target.closest(".d-group-menu") !== null) return;
      const trigger = triggerRefs.current[menuFor];
      if (target !== null && trigger !== undefined && trigger !== null && trigger.contains(target)) return;
      menuForRef.current = null;
      setMenuFor(null);
    };
    document.addEventListener("mousedown", onPointerDown);
    return () => document.removeEventListener("mousedown", onPointerDown);
  }, [menuFor]);

  useEffect(
    () => () => {
      menuForRef.current = null;
    },
    []
  );

  const proposalsState = useGroupRead((fn) => readHostlessProposals(fn), fetchFn, canRead);
  const recoveryState = useGroupRead((fn) => readHostlessRecovery(fn), fetchFn, canRead);
  const invitesState = useGroupRead(
    (fn) => readGroupInvitesPage(groupId, fn),
    fetchFn,
    canRead && isAdmin
  );

  const machineCopyNotice =
    copyState?.kind === "machine"
      ? copyState.ok
        ? tr(`已复制机器名：${copyState.label}`, `Copied machine name: ${copyState.label}`)
        : tr("无法访问剪贴板；请手动复制机器名。", "Clipboard unavailable; select and copy the machine name manually.")
      : "";
  const inviteCopyNotice =
    copyState?.kind === "invite-link"
      ? copyState.ok
        ? tr("已复制邀请链接。", "Invite link copied.")
        : tr("无法访问剪贴板；请手动复制邀请链接。", "Clipboard unavailable; select and copy the invite link manually.")
      : copyState?.kind === "invite-code"
        ? copyState.ok
          ? tr("已复制邀请码。", "Invite code copied.")
          : tr("无法访问剪贴板；请手动复制邀请码。", "Clipboard unavailable; select and copy the invite code manually.")
        : "";

  const copyMachineName = (row: GroupMemberRow) => {
    closeMenu(true);
    void copyText(row.name).then((ok) => {
      setCopyState({ kind: "machine", target: row.id, ok, label: row.name });
    });
  };
  const copyInvite = (kind: "invite-link" | "invite-code", value: string, label: string) => {
    void copyText(value).then((ok) => {
      setCopyState({ kind, target: label, ok, label });
    });
  };

  const onMenuKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const items = Array.from(menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? []);
    if (items.length === 0) return;
    const active = document.activeElement;
    const index = items.findIndex((item) => item === active);
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closeMenu(true);
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      items[index < 0 ? 0 : (index + 1) % items.length]?.focus();
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      items[index < 0 ? items.length - 1 : (index - 1 + items.length) % items.length]?.focus();
    } else if (event.key === "Home") {
      event.preventDefault();
      items[0]?.focus();
    } else if (event.key === "End") {
      event.preventDefault();
      items[items.length - 1]?.focus();
    } else if (event.key === "Tab") {
      closeMenu(false);
    }
  };

  const onlineTag = !canRead ? (
    <span className="d-group-tag is-gray" data-lf-group-machines-online="true">
      {tr("在线状态未读取", "Online status not read")}
    </span>
  ) : fleet !== null ? (
    <span
      className={"d-group-tag " + (counts.unknown > 0 ? "is-gray" : "is-green")}
      data-lf-group-machines-online="true"
    >
      {tr(`${counts.online} 在线`, `${counts.online} online`)}
    </span>
  ) : fleetFailure !== null ? (
    <span className="d-group-tag is-amber" data-lf-group-machines-online="true">
      {tr("在线状态读取失败", "Online status unavailable")}
    </span>
  ) : (
    <span className="d-group-tag is-gray" data-lf-group-machines-online="true">
      {tr("读取在线状态…", "Reading online status…")}
    </span>
  );

  return (
    <div className="d-group-page d-group-machines" data-lf-group-machines="true">
      <div
        className="d-group-readonly"
        role="note"
        data-lf-group-readonly="true"
        data-lf-group-readonly-banner="true"
        data-lf-group-readonly-note="true"
      >
        <span className="d-group-readonly-icon" aria-hidden="true">
          <Icon name="lock" size={15} />
        </span>
        <span>
          {tr(
            "群组页面只读观察；本页不能暂停、审批或结束远程任务。要停止或恢复 AI，请用任务所在机器的桌面托盘 Stop/Resume AI Work 或 scripts/operator-stop。打开其他机器会切换顶栏当前机器，用于查看它的只读线程。",
            "Group pages are read-only: pause, takeover, approval and ending a task happen only on the task machine's local page. Opening another machine switches the topbar's current machine so you can view its tasks and tools."
          )}
        </span>
      </div>

      {!canRead && (
        <Notice tone="amber" hook="status-unread" role="status">
          {tr(
            "群组状态读取失败，当前显示缓存信息；在线状态、邀请、待确认变更与恢复明细尚未读取。请使用页面顶部提示中的「重试」重新读取群组状态。",
            "The group state read failed, so cached information is shown; online status, invites, pending changes and recovery details have not been read. Use Retry in the page-level notice to read the group state again."
          )}
        </Notice>
      )}
      {fleetFailure !== null && (
        <ReadError
          label={tr("在线状态读取失败：", "Could not read online status: ")}
          text={
            fleetFailure.kind === "unavailable"
              ? tr("此版本未提供群组在线状态读取。", "Online status is not available on this build.")
              : dFailureText(fleetFailure)
          }
          onRetry={onRetryFleet}
          hook="fleet"
          retryHook="fleet"
          fleetRetry
          fleetWarning
        />
      )}

      <section
        className="d-group-card"
        data-lf-group-machines-card="true"
        data-lf-group-member-card="true"
        aria-labelledby="dgm-machines-title"
      >
        <CardHead
          icon="users"
          id="dgm-machines-title"
          title={tr("成员机器", "Member machines")}
          sub={tr(
            "成员由管理员共同确认加入；每台机器自己持有的群组状态决定它的角色与归属。",
            "Members are added by admin co-signing; each machine's own group state decides its role and membership."
          )}
          actions={
            <>
              <span className="d-group-tag is-gray" data-lf-group-machines-total="true">
                {tr(`${rows.length} 台`, `${rows.length} machine${rows.length === 1 ? "" : "s"}`)}
              </span>
              {onlineTag}
              <span
                className="d-group-copy-feedback"
                role="status"
                aria-live="polite"
                data-lf-group-machine-copy-status="true"
                data-lf-group-copy-feedback="true"
              >
                {machineCopyNotice}
              </span>
            </>
          }
        />
        {rows.length === 0 ? (
          <div className="d-group-empty is-compact" data-lf-group-machines-empty="true">
            <p className="d-group-empty-title">{tr("群组里还没有成员", "No members in the group yet")}</p>
            <p className="d-group-empty-text">
              {tr("邀请区块仍可使用；对方接受后机器会出现在这里。", "The invite section is still usable; the machine appears here once it accepts.")}
            </p>
          </div>
        ) : (
          <div className="d-group-table-wrap">
            <table
              className="d-group-table"
              data-lf-group-member-table="true"
              data-lf-machine-table="true"
              aria-label={tr("成员机器", "Member machines")}
            >
              <thead>
                <tr>
                  <th scope="col">{tr("机器", "Machine")}</th>
                  <th scope="col">{tr("角色", "Role")}</th>
                  <th scope="col">{tr("状态", "Status")}</th>
                  <th scope="col" className="d-group-col-optional">
                    {tr("版本", "Version")}
                  </th>
                  <th scope="col" className="d-group-col-optional">
                    {tr("最近在线", "Last seen")}
                  </th>
                  <th scope="col" className="d-group-col-actions">
                    {tr("操作", "Actions")}
                  </th>
                </tr>
              </thead>
              <tbody>
                {rows.map((row) => {
                  const tone = row.presence === "online" ? "" : row.presence === "offline" ? " is-offline" : " is-unknown";
                  const menuId = `d-group-machine-menu-${row.id}`;
                  const menuOpen = menuFor === row.id;
                  return (
                    <tr
                      key={row.id}
                      className={"d-group-row" + tone}
                      data-lf-machine-row={row.id}
                      data-lf-group-member={row.id}
                      data-lf-group-member-role={row.role}
                      data-lf-group-member-presence={row.presence}
                    >
                      <th scope="row">
                        <MachineNameCell row={row} tr={tr} />
                        {row.error !== null && (
                          <span className="d-group-row-error" data-lf-machine-row-error={row.id}>
                            {row.error}
                          </span>
                        )}
                      </th>
                      <td>{D_ROLE[row.role] ?? (row.role !== "" ? row.role : "—")}</td>
                      <td>
                        <PresenceTag presence={row.presence} />
                      </td>
                      <td className="d-group-col-optional d-group-mono">{row.version ?? "—"}</td>
                      <td
                        className="d-group-col-optional"
                        title={row.lastSeenMs !== null ? formatLocalFull(row.lastSeenMs) : undefined}
                      >
                        {lastSeenText(row, now, tr)}
                      </td>
                      <td className="d-group-col-actions">
                        <div className="d-group-row-actions">
                          <button
                            type="button"
                            className="d-group-btn is-mini"
                            data-lf-group-open-machine={row.id}
                            data-lf-machine-open={row.id}
                            aria-label={tr(`打开 ${row.name}`, `Open ${row.name}`)}
                            onClick={() => onOpenMachine(row.id)}
                          >
                            {tr("打开", "Open")}
                          </button>
                          <div className="d-group-menu-wrap">
                            <button
                              type="button"
                              ref={(node) => {
                                triggerRefs.current[row.id] = node;
                              }}
                              className="d-group-btn is-mini is-icon d-group-menu-trigger"
                              aria-haspopup="menu"
                              aria-expanded={menuOpen}
                              aria-controls={menuOpen ? menuId : undefined}
                              aria-label={tr(`更多操作：${row.name}`, `More actions: ${row.name}`)}
                              data-lf-group-machine-menu={row.id}
                              data-lf-machine-menu={row.id}
                              onClick={() => setMenu(menuOpen ? null : row.id)}
                              onKeyDown={(event) => {
                                if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                                  event.preventDefault();
                                  setMenu(row.id);
                                }
                              }}
                            >
                              <Icon name="more" size={16} />
                            </button>
                            {menuOpen && (
                              <div
                                ref={menuRef}
                                id={menuId}
                                className="d-group-menu"
                                role="menu"
                                aria-label={tr(`机器操作：${row.name}`, `Machine actions: ${row.name}`)}
                                data-lf-group-machine-menu-list={row.id}
                                data-lf-machine-menu-list={row.id}
                                onKeyDown={onMenuKeyDown}
                              >
                                <button
                                  type="button"
                                  role="menuitem"
                                  className="d-group-menu-item"
                                  data-lf-group-machine-detail={row.id}
                                  onClick={() => {
                                    closeMenu();
                                    onOpenMachine(row.id);
                                  }}
                                >
                                  <Icon name="machine" size={14} />
                                  {tr("查看详情", "View details")}
                                </button>
                                <button
                                  type="button"
                                  role="menuitem"
                                  className="d-group-menu-item"
                                  data-lf-group-machine-copy={row.id}
                                  onClick={() => copyMachineName(row)}
                                >
                                  <Icon name="copy" size={14} />
                                  {tr("复制机器名", "Copy machine name")}
                                </button>
                                {isAdmin && !row.isSelf && (
                                  <button
                                    type="button"
                                    role="menuitem"
                                    className="d-group-menu-item"
                                    data-lf-group-machine-manage={row.id}
                                    onClick={() => {
                                      closeMenu();
                                      onOpenGroupPanel();
                                    }}
                                  >
                                    <Icon name="shield" size={14} />
                                    {tr("移除管理员或机器…", "Remove admin or machine…")}
                                  </button>
                                )}
                              </div>
                            )}
                          </div>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
        <p className="d-group-table-note" data-lf-group-machines-note="true">
          {fleetFailure !== null
            ? tr(
                "Fleet 读取未完成，上面只显示本机规范成员表；在线状态可能不完整。",
                "The Fleet read did not complete; only this machine's canonical member list is shown above, so online status may be incomplete."
              )
            : fleetLoading
              ? tr("正在读取在线状态…", "Reading online status…")
              : !canRead
                ? tr("群组状态读取失败，在线状态未读取。", "The group state read failed, so online status was not read.")
                : tr(
                    "成员由管理员共同确认加入或移除；离线机器仍保留在群组里。移除管理员或机器在「群组管理」中发起并需要共同确认。",
                    "Members are added or removed by admin co-signing; offline machines stay in the group. Removing an admin or machine is started in Group management and needs co-signing."
                  )}
        </p>
      </section>

      <div className="d-group-machines-split">
        <InviteCard
          status={status}
          canRead={canRead}
          isAdmin={isAdmin}
          read={invitesState.read}
          loading={invitesState.loading}
          reload={invitesState.reload}
          copyState={copyState}
          onCopy={copyInvite}
          copyNotice={inviteCopyNotice}
          onOpenAddMachine={onOpenAddMachine}
          onOpenGroupPanel={onOpenGroupPanel}
        />
        <CoSignCard
          status={status}
          view={view}
          canRead={canRead}
          isAdmin={isAdmin}
          proposals={proposalsState}
          recovery={recoveryState}
          now={now}
          onOpenProposals={onOpenProposals}
          onOpenRecovery={onOpenRecovery}
          onOpenGroupPanel={onOpenGroupPanel}
        />
      </div>
    </div>
  );
}

export function DGroupMachines(props: DGroupCommonProps): JSX.Element {
  if (props.status === null) return <GroupPageLoading page="machines" />;
  return <MachinesBody {...props} status={props.status} />;
}

// ── 群组 · 活动 ───────────────────────────────────────────────────────────────────────────────

function ExplainerCard(): JSX.Element {
  const tr = useTr();
  return (
    <section
      className="d-group-card"
      data-lf-group-activity-explainer="true"
      data-lf-activity-explainer="true"
      aria-labelledby="dga-explainer-title"
    >
      <CardHead
        icon="info"
        id="dga-explainer-title"
        title={tr("如何理解这份活动", "How to read this activity")}
      />
      <dl className="d-group-explain-list">
        <div>
          <dt>{tr("范围", "Scope")}</dt>
          <dd>
            {tr(
              "只显示当前可达机器发来的活动；离线机器的记录会缺失，不代表没有发生。",
              "Only activity sent by currently reachable machines is shown; records from offline machines are missing, which does not mean nothing happened."
            )}
          </dd>
        </div>
        <div>
          <dt>{tr("来源", "Source")}</dt>
          <dd>
            {tr(
              "来自群组内直接调用的审计：操作者与凭据、目标机器、工具与结果。令牌、策略与成员变更在「接入与策略」或「群组管理」中查看；完整审计留在各自机器的本机。",
              "The audit of direct calls inside the group: actor and credential, target machine, tool and result. Token, policy and membership changes are viewed under Access & policy or Group management; the complete audit stays on each machine."
            )}
          </dd>
        </div>
        <div>
          <dt>
            <span className="d-group-tag is-amber">{tr("只读", "Read-only")}</span>
          </dt>
          <dd>
            {tr(
              "这里不能暂停或结束任务；请用任务所在机器的桌面托盘 Stop/Resume AI Work 或 scripts/operator-stop。",
              "Tasks cannot be paused, taken over or confirmed here; go to the local page of the machine running the task."
            )}
          </dd>
        </div>
      </dl>
    </section>
  );
}

function ActivityBody(props: DGroupCommonProps & { status: HostlessStatus }): JSX.Element {
  const { status, view, thisId, fleetRead, fetchFn, onRetryFleet, onOpenMachines } = props;
  const tr = useTr();
  const now = Date.now();
  const canRead = view.canReadFleet;

  const auditStateRead = useGroupRead((fn) => readHostlessAudit(GROUP_ACTIVITY_AUDIT_LIMIT, fn), fetchFn, canRead);
  const [category, setCategory] = useState<ActivityFilter>("all");
  const [query, setQuery] = useState("");
  // Older pages loaded on demand (the Activity API caps one page at 200). Reset whenever the
  // newest page is re-read so a refresh never leaves stale rows mixed with a new window.
  const [olderRows, setOlderRows] = useState<HostlessAuditRow[]>([]);
  const [olderHasMore, setOlderHasMore] = useState(false);
  const [olderOldestMs, setOlderOldestMs] = useState<number | null>(null);
  const [olderLoading, setOlderLoading] = useState(false);
  const [olderFailure, setOlderFailure] = useState<HostlessRead<unknown> | null>(null);

  const audit = auditStateRead.read !== null && auditStateRead.read.kind === "ok" ? auditStateRead.read.value : null;
  useEffect(() => {
    setOlderRows([]);
    setOlderHasMore(false);
    setOlderOldestMs(null);
    setOlderFailure(null);
    setOlderLoading(false);
  }, [audit]);
  const auditError =
    !auditStateRead.loading && auditStateRead.read !== null && auditStateRead.read.kind !== "ok"
      ? dFailureText(auditStateRead.read)
      : null;
  const auditState: ActivityAuditState = audit !== null ? "ok" : auditError !== null ? "failed" : canRead ? "loading" : "unknown";
  const fleet = fleetRead !== null && fleetRead.kind === "ok" ? fleetRead.value : null;
  const fleetFailure = fleetRead !== null && fleetRead.kind !== "ok" ? fleetRead : null;
  const fleetLoading = canRead && fleetRead === null;

  const allLines = useMemo(() => {
    if (audit === null) return [];
    const seen = new Set<string>();
    const merged: HostlessAuditRow[] = [];
    for (const row of [...audit.lines, ...olderRows]) {
      const key = `${row.tsMs ?? ""}|${row.trace ?? ""}|${row.tool}|${row.deviceId}|${row.callerDeviceId ?? ""}|${row.outcome}|${row.status ?? ""}`;
      if (seen.has(key)) continue;
      seen.add(key);
      merged.push(row);
    }
    return merged;
  }, [audit, olderRows]);
  const views = useMemo(() => (audit !== null ? buildActivityRows(allLines, status, tr) : []), [audit, allLines, status, tr]);
  const counts = useMemo(() => activityCounts(views), [views]);
  const filtered = useMemo(() => filterActivityRows(views, category, query), [views, category, query]);
  const groups = useMemo(() => groupActivityRows(filtered), [filtered]);
  const machines = useMemo(
    () => activityMachineRows(status, fleet, audit, auditState, thisId),
    [status, fleet, audit, auditState, thisId]
  );
  const reachableCount = activityReachableCount(machines);
  const offlineNames = activityOfflineNames(machines);
  const filtersActive = category !== "all" || query.trim() !== "";
  const clearFilters = () => {
    setCategory("all");
    setQuery("");
  };
  const refresh = () => {
    setOlderRows([]);
    setOlderHasMore(false);
    setOlderOldestMs(null);
    setOlderFailure(null);
    auditStateRead.reload();
    onRetryFleet();
  };
  const hasOlder = audit !== null && (olderRows.length > 0 ? olderHasMore : activityWindowHasMore(audit));
  const olderCursor = olderOldestMs ?? audit?.window.oldestMs ?? audit?.lines[audit.lines.length - 1]?.tsMs ?? null;
  const loadOlder = async () => {
    if (audit === null || olderLoading || olderCursor === null) return;
    setOlderLoading(true);
    setOlderFailure(null);
    const result = await readHostlessAudit(GROUP_ACTIVITY_AUDIT_LIMIT, fetchFn, olderCursor);
    if (result.kind === "ok") {
      setOlderRows((rows) => [...rows, ...result.value.lines]);
      setOlderHasMore(activityWindowHasMore(result.value));
      setOlderOldestMs(
        result.value.window.oldestMs ??
          result.value.lines[result.value.lines.length - 1]?.tsMs ??
          null
      );
    } else {
      setOlderFailure(result);
    }
    setOlderLoading(false);
  };

  const headerSource =
    audit !== null
      ? tr(
          `来自 ${reachableCount} 台可达机器`,
          `From ${reachableCount} reachable machine${reachableCount === 1 ? "" : "s"}`
        )
      : auditStateRead.loading
        ? tr("正在读取…", "Reading…")
        : auditError !== null
          ? tr("读取失败", "Read failed")
          : tr("未读取", "Not read");

  const truncated = activityWindowTruncated(audit);
  const windowLimit = audit?.window.limit ?? GROUP_ACTIVITY_AUDIT_LIMIT;
  const loadedOlder = olderRows.length > 0;
  const countPart =
    audit === null
      ? ""
      : filtersActive
        ? tr(`已显示 ${filtered.length} / ${views.length} 条`, `Showing ${filtered.length} of ${views.length}`)
        : hasOlder
          ? loadedOlder
            ? tr(`已加载最近 ${views.length} 条（每页上限 ${windowLimit} 条）`, `Loaded the latest ${views.length} (up to ${windowLimit} per page)`)
            : tr(`已显示最近 ${views.length} 条（上限 ${windowLimit} 条）`, `Showing the latest ${views.length} (limit ${windowLimit})`)
          : loadedOlder || !truncated
            ? tr(`已显示全部 ${views.length} 条`, `Showing all ${views.length}`)
            : tr(`已显示最近 ${views.length} 条（上限 ${windowLimit} 条）`, `Showing the latest ${views.length} (limit ${windowLimit})`);
  const reachablePart =
    audit === null
      ? ""
      : tr(`来自 ${reachableCount} 台可达机器`, `from ${reachableCount} reachable machine${reachableCount === 1 ? "" : "s"}`);
  const offlinePart =
    audit !== null && offlineNames.length > 0
      ? tr(`（${offlineNames.join("、")} 当前离线）`, ` (${offlineNames.join(", ")} offline now)`)
      : "";
  const rangeText = audit !== null ? `${countPart} · ${reachablePart}${offlinePart}` : "";

  return (
    <div className="d-group-page d-group-activity" data-lf-group-activity="true">
      <div className="d-group-filterbar" data-lf-group-activity-filters="true" data-lf-activity-filters="true">
        <div className="d-group-chips" role="group" aria-label={tr("活动类型筛选", "Activity type filter")}>
          {(["all", "task", "group", "access"] as const).map((key) => {
            const count = key === "all" ? counts.all : counts[key];
            const active = category === key;
            return (
              <button
                key={key}
                type="button"
                className={"d-group-chip" + (active ? " is-active" : "")}
                aria-pressed={active}
                data-lf-group-activity-filter={key}
                data-lf-activity-filter={key}
                data-lf-group-activity-count={key}
                onClick={() => setCategory(key)}
              >
                {activityCategoryLabel(key, tr)}
                <span className="d-group-chip-count">{count}</span>
              </button>
            );
          })}
        </div>
        <div className="d-group-search">
          <span className="d-group-search-icon" aria-hidden="true">
            <Icon name="search" size={14} />
          </span>
          <input
            type="search"
            className="d-group-search-input"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder={tr("搜索活动…", "Search activity…")}
            aria-label={tr("搜索活动", "Search activity")}
            data-lf-group-activity-search="true"
            data-lf-activity-search="true"
          />
        </div>
      </div>

      <div className="d-group-activity-layout">
        <div className="d-group-activity-main">
          <section
            className="d-group-card d-group-timeline-card"
            data-lf-group-activity-timeline="true"
            data-lf-activity-timeline="true"
            aria-labelledby="dga-timeline-title"
          >
            <CardHead
              icon="activity"
              id="dga-timeline-title"
              title={tr("群组活动", "Group activity")}
              sub={tr(
                "活动来自当前可达的机器，不是完整记录；离线机器的活动可能缺失。",
                "Activity comes from currently reachable machines and is not a complete record; offline machines' activity may be missing."
              )}
              actions={
                <span className="d-group-tag is-gray" data-lf-group-activity-reachable="true">
                  {headerSource}
                </span>
              }
            />
            {audit !== null && views.length > 0 && (hasOlder || loadedOlder) && (
              <p className="d-group-window-note" data-lf-group-activity-window="true" role="status">
                {hasOlder
                  ? tr(
                      `已加载最近 ${views.length} 条（每页最多 ${windowLimit} 条），还有更早记录`,
                      `Loaded the latest ${views.length} (up to ${windowLimit} per page); older records exist`
                    )
                  : tr(`已加载全部 ${views.length} 条`, `Loaded all ${views.length}`)}
              </p>
            )}
            {!canRead && (
              <Notice tone="amber" hook="activity-unread" role="status">
                {tr(
                  "群组状态读取失败，当前显示缓存信息；活动明细尚未读取。请使用页面顶部提示中的「重试」重新读取群组状态。",
                  "The group state read failed, so cached information is shown; activity details have not been read. Use Retry in the page-level notice to read the group state again."
                )}
              </Notice>
            )}
            {auditError !== null && (
              <ReadError
                label={tr("群组活动读取失败：", "Could not read group activity: ")}
                text={auditError}
                onRetry={refresh}
                hook="activity"
                retryHook="activity"
                activityError
                activityRetry
              />
            )}
            {canRead && auditStateRead.loading && audit === null && (
              <LoadingLine hook="activity" activity>
                {tr("正在读取群组活动…", "Reading group activity…")}
              </LoadingLine>
            )}
            {audit !== null && auditStateRead.loading && (
              <p className="d-group-refreshing" role="status" data-lf-group-activity-refreshing="true">
                {tr("正在刷新活动…", "Refreshing activity…")}
              </p>
            )}
            {audit !== null && (audit.unreachable.length > 0 || audit.partial) && (
              <div className="d-group-notice is-amber" role="status" data-lf-group-activity-unreachable="true">
                {audit.unreachable.length > 0
                  ? tr(
                      `未应答的机器：${audit.unreachable.map((entry) => entry.name || entry.id.slice(0, 12)).join("、")}。它们的活动可能缺失。`,
                      `Machines that did not answer: ${audit.unreachable.map((entry) => entry.name || entry.id.slice(0, 12)).join(", ")}. Their activity may be missing.`
                    )
                  : tr("部分机器未应答，记录可能不完整。", "Some machines did not answer; the record may be incomplete.")}
              </div>
            )}
            {audit !== null && views.length === 0 && (
              <div className="d-group-empty" data-lf-group-activity-empty="true" data-lf-activity-empty="true">
                <span className="d-group-empty-icon" aria-hidden="true">
                  <Icon name="activity" size={18} />
                </span>
                <p className="d-group-empty-title">{tr("还没有群组活动", "No group activity yet")}</p>
                <p className="d-group-empty-text">
                  {tr(
                    "来自当前可达机器的群组活动会显示在这里。",
                    "Group activity from currently reachable machines appears here."
                  )}
                </p>
              </div>
            )}
            {audit !== null && views.length > 0 && filtered.length === 0 && (
              <div
                className="d-group-empty"
                data-lf-group-activity-no-match="true"
                data-lf-activity-nomatch="true"
              >
                <span className="d-group-empty-icon" aria-hidden="true">
                  <Icon name="search" size={18} />
                </span>
                <p className="d-group-empty-title">{tr("没有匹配的活动", "No matching activity")}</p>
                <p className="d-group-empty-text">
                  {tr(
                    "当前筛选与搜索条件下没有活动。",
                    "No activity matches the current filter and search."
                  )}
                </p>
                <button
                  type="button"
                  className="d-group-btn"
                  data-lf-group-activity-clear="true"
                  data-lf-activity-clear="true"
                  onClick={clearFilters}
                >
                  {tr("清除筛选", "Clear filters")}
                </button>
              </div>
            )}
            {groups.length > 0 && (
              <div className="d-group-days" data-lf-group-activity-days="true" data-lf-activity-list="true">
                {groups.map((group) => (
                  <div
                    key={group.key}
                    className="d-group-day"
                    data-lf-group-activity-day={group.key}
                    data-lf-activity-date={group.key}
                  >
                    <h3 className="d-group-day-title">{group.label}</h3>
                    <ul className="d-group-timeline">
                      {group.rows.map((view) => (
                        <ActivityRowItem key={view.key} view={view} hook="activity" />
                      ))}
                    </ul>
                  </div>
                ))}
              </div>
            )}
            {olderFailure !== null && (
              <p className="d-group-notice is-amber" role="alert" data-lf-group-activity-older-error="true">
                {tr("加载更早记录失败：", "Could not load older activity: ")}
                {dFailureText(olderFailure)}
              </p>
            )}
            <div className="d-group-activity-foot" data-lf-activity-foot="true">
              <span className="d-group-range" data-lf-group-activity-range="true" data-lf-activity-count="true">
                {audit !== null
                  ? rangeText
                  : auditStateRead.loading
                    ? tr("正在读取活动…", "Reading activity…")
                    : auditError !== null
                      ? tr("活动尚未读取；请重试。", "Activity has not been read; retry.")
                      : tr("活动尚未读取。", "Activity has not been read.")}
              </span>
              <span className="d-group-foot-actions">
                {audit !== null && hasOlder && (
                  <button
                    type="button"
                    className="d-group-btn"
                    data-lf-group-activity-older="true"
                    data-lf-activity-older="true"
                    disabled={olderLoading || olderCursor === null}
                    onClick={() => void loadOlder()}
                  >
                    {olderLoading ? tr("正在加载更早…", "Loading older…") : tr("加载更早", "Load older")}
                  </button>
                )}
                <button
                  type="button"
                  className="d-group-btn"
                  data-lf-group-activity-refresh="true"
                  data-lf-activity-refresh="true"
                  disabled={auditStateRead.loading}
                  onClick={refresh}
                >
                  <Icon name="refresh" size={13} />
                  {auditStateRead.loading ? tr("正在刷新…", "Refreshing…") : tr("刷新活动", "Refresh activity")}
                </button>
              </span>
            </div>
          </section>
        </div>

        <aside className="d-group-activity-side">
          <ExplainerCard />
          <section
            className="d-group-card"
            data-lf-group-online-panel="true"
            data-lf-activity-online="true"
            aria-labelledby="dga-online-title"
          >
            <CardHead
              icon="machine"
              id="dga-online-title"
              title={tr("机器在线情况", "Machine availability")}
              sub={tr(
                "活动是否完整，取决于机器此刻是否可达。",
                "Whether activity is complete depends on which machines are reachable right now."
              )}
            />
            {!canRead && (
              <Notice tone="amber" hook="online-status-unread" role="status">
                {tr(
                  "群组状态读取失败，当前在线情况只来自本机缓存观测。",
                  "The group state read failed; availability below comes only from this machine's cached observation."
                )}
              </Notice>
            )}
            {fleetFailure !== null && (
              <ReadError
                label={tr("在线状态读取失败：", "Could not read online status: ")}
                text={
                  fleetFailure.kind === "unavailable"
                    ? tr("此版本未提供群组在线状态读取。", "Online status is not available on this build.")
                    : dFailureText(fleetFailure)
                }
                onRetry={onRetryFleet}
                hook="activity-fleet"
                retryHook="activity-fleet"
                fleetRetry
                fleetWarning
              />
            )}
            {fleetLoading && (
              <p className="d-group-table-note" role="status">
                {tr("正在读取在线状态…", "Reading online status…")}
              </p>
            )}
            {audit === null && auditError !== null && (
              <p className="d-group-table-note" data-lf-group-online-audit-missing="true">
                {tr(
                  "活动读取失败，下面的“活动完整/暂停”状态暂时未知。",
                  "The activity read failed, so whether each machine's activity is complete is currently unknown."
                )}
              </p>
            )}
            {machines.length === 0 && (
              <p className="d-group-subempty">{tr("群组里还没有机器。", "No machines in the group yet.")}</p>
            )}
            {machines.length > 0 && (
              <ul className="d-group-online-list" data-lf-group-online-list="true">
                {machines.map((machine) => {
                  const onlineTone = machine.online === true ? "online" : machine.online === false ? "offline" : "unknown";
                  const statusWord =
                    machine.online === true
                      ? tr("在线", "Online")
                      : machine.online === false
                        ? tr("离线", "Offline")
                        : tr("尚未观测", "Not observed yet");
                  const base = machine.isSelf
                    ? tr("本机", "This machine")
                    : machine.online === true
                      ? tr("群组直连", "Direct group peer")
                      : machine.online === false
                        ? machine.lastSeenMs !== null
                          ? tr(`离线 ${relativeDuration(machine.lastSeenMs, now, tr)}`, `Offline ${relativeDuration(machine.lastSeenMs, now, tr)}`)
                          : tr("离线", "Offline")
                        : tr("尚未观测", "Not observed yet");
                  const activityWord =
                    auditState === "ok"
                      ? machine.activityComplete === true
                        ? tr("活动完整", "activity complete")
                        : machine.activityComplete === false
                          ? tr("活动暂停", "activity paused")
                          : tr("活动情况待确认", "activity not confirmed")
                      : auditState === "loading"
                        ? tr("活动读取中", "reading activity")
                        : auditState === "failed"
                          ? tr("活动状态未读出", "activity state not read")
                          : tr("活动情况未确认", "activity not confirmed");
                  return (
                    <li
                      key={machine.id}
                      className={"d-group-online-row is-" + onlineTone}
                      data-lf-group-online-member={machine.id}
                      data-lf-group-online-state={onlineTone}
                    >
                      <span className="d-group-online-main">
                        <span className="d-group-online-name">
                          <b>{machine.name}</b>
                          {machine.isSelf && <span className="d-group-self-tag">{tr("本机", "This machine")}</span>}
                        </span>
                        <span className="d-group-online-sub">
                          {base} · {activityWord}
                        </span>
                      </span>
                      <span className={"d-group-presence is-" + onlineTone}>
                        <i aria-hidden="true" />
                        {statusWord}
                      </span>
                    </li>
                  );
                })}
              </ul>
            )}
            {audit !== null && audit.unreachable.length > 0 && (
              <p className="d-group-table-note" data-lf-group-online-unreachable="true">
                {tr(
                  `活动未应答：${audit.unreachable.map((entry) => entry.name || entry.id.slice(0, 12)).join("、")}。`,
                  `Activity did not answer from: ${audit.unreachable.map((entry) => entry.name || entry.id.slice(0, 12)).join(", ")}.`
                )}
              </p>
            )}
            {onOpenMachines !== undefined && (
              <div className="d-group-card-foot">
                <span className="d-group-foot-text">{tr("需要机器管理？", "Need machine management?")}</span>
                <button
                  type="button"
                  className="d-group-btn"
                  data-lf-group-open-machines="true"
                  data-lf-activity-open-machines="true"
                  onClick={onOpenMachines}
                >
                  {tr("前往群组 · 机器", "Go to Group · Machines")}
                </button>
              </div>
            )}
          </section>
        </aside>
      </div>
    </div>
  );
}

export function DGroupActivity(props: DGroupCommonProps): JSX.Element {
  if (props.status === null) return <GroupPageLoading page="activity" />;
  return <ActivityBody {...props} status={props.status} />;
}
