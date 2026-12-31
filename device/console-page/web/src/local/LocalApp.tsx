/**
 * The local-first operator page (design 2026-12-17 §3, hostless page contract slice 4): one local
 * origin, no sign-in, no operator token, no cookie, and no Fleet reads until this machine belongs
 * to a group.
 *
 * The page is four facts and their derivations (design §6): membership (checking / local only /
 * joined / removed / left / legacy-pending / read failed with cached facts), the address route,
 * the remembered last route, and the selected machine. Everything else is drawn from those:
 *   - rail: MACHINE (Terminal, Screen, Files, Runs, Tools, Machine) + FLEET only while joined;
 *   - topbar: machine / surface breadcrumb, one status pill, the group chip, the avatar menu;
 *   - onboarding: Use this machine only / Create a group / Join a group on first run;
 *   - group panel: hostless group facts, members, MCP endpoints and role-gated actions;
 *   - six machine tabs, reused from the existing page components through the same `Grant` shape;
 *   - Fleet pages: Overview, Machines, Activity, Access, each with bounded reads and Retry.
 *
 * The shell's membership facts come from `HostlessStatus` through `deriveGroupView`: one pure
 * derivation picks the chip, footer, tray word and banners. Hostless remote calls go directly from
 * the caller to the target over the group's mesh session (`POST /api/group/mcp`), never through a
 * host aggregator; the local machine's tool calls go to `POST /api/local/mcp` through the transport
 * switch in `localDoor.ts`.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Device, Session } from "../api";
import { noteLocalScope } from "../deviceLocal";
import { FilesPage } from "../FilesPage";
import { enterLocalDoor, leaveLocalDoor } from "../localDoor";
import {
  readRememberedRoute,
  readSelectedTaskId,
  readSelectedTaskPin,
  resolveHash,
  routeHash,
  writeOnboarded,
  writeRememberedRoute,
  writeSelectedTaskId,
  writeSelectedTaskPin,
  DEFAULT_LOCAL_HASH,
  machineKey,
  readCachedHostlessStatus,
  readOnboarded,
  writeCachedHostlessStatus
} from "../localRoutes";
import type { FleetPage, LocalRoute, SettingsTab } from "../localRoutes";
import {
  deriveGroupView,
  emptyHostlessStatus,
  type GroupView,
  type HostlessBanner,
  type HostlessFleet,
  type HostlessStatus
} from "./localGroupModel";
import {
  decideApproval,
  getTask,
  hostlessStatusFromLegacy,
  listApprovals,
  listTasks,
  localMachineFacts,
  operatorSnapshot,
  pause as pauseTaskApi,
  readGroupStatusModel,
  readHostlessFleet,
  readLocalSnapshot,
  syncGroup,
  type FetchLike,
  type GroupStatusModelRead,
  type LocalSnapshot
} from "../localApi";
import type { HostlessRead } from "../localApi";
import { navigate } from "../navigation";
import { RunsPage } from "../RunsPage";
import { ScreenPage } from "../ScreenPage";
import { TerminalWorkspace } from "../TerminalWorkspace";
import { callTool, type Grant } from "../terminal";
import type { RunRecord } from "../runFormat";
import { DRecords } from "./DRecords";
import { cancelCall, clearTestTasks, endTask as endTaskApi, handback as handbackApi, takeover as takeoverApi } from "./operatorApi";
import { readAccessClients } from "./accessApi";
import type { PanelView } from "./LocalGroup";
import { DGroupPanel } from "./DGroupPanel";
import { DOnboarding } from "./DOnboarding";
import type { DFleetCommonProps } from "./DFleet";
import { DGroupActivity, DGroupMachines, DGroupOverview } from "./DGroupPages";
import { D_ROLE, dBannerText } from "./dGroupCopy";
import { aiActionFailure, aiFailureDetail, useAiCopy } from "./localAiCopy";
import { useLocale, useTr } from "./locale";
import { trayStopOrResume } from "./trayCopy";
import {
  aiDefaultWindow,
  aiCurrentCallView,
  aiFollowTarget,
  aiLiveStatus,
  aiMergeApprovals,
  aiMergeOperator,
  aiMergeTaskRead,
  aiMergeTaskReadUnderEvents,
  aiPendingApprovals,
  aiRecentTasks,
  aiReconcileTaskList,
  aiRemoveTasks,
  aiTasksNewestFirst,
  aiTaskView,
  aiTaskWindows,
  type AiApproval,
  type AiInflightCall,
  type AiTask,
  type AiWindowKind
} from "./localAiModel";
import { useLocalFeed } from "./localFeed";
import { observeWanted, useTaskObserve } from "./useTaskObserve";
import { useTaskTails } from "./useTaskTails";
import { useWorkbenchRecords } from "./useWorkbenchRecords";
import { overlayRemoteTask, useRemoteObserve } from "./useRemoteObserve";
import type { DDecisionError, DLocalTool, DWorkbenchProps } from "./DWorkbench";
import { desktopFollowTarget, desktopRunningTasks, desktopTopbarStatus } from "./dDesktopModel";
import type { DDesktopProps } from "./dDesktopTypes";
import { DLocalToolsDrawer } from "./DLocalToolsDrawer";
import { DMachineSystemPage, DMachineToolsPage } from "./DMachinePages";
import { DShell } from "./DShell";
import { DHome } from "./DHome";
import { DSettings } from "./DSettings";
import { DInviteAccess } from "./DInviteAccess";
import { DUpdateRollback } from "./DUpdateRollback";
import { DDesktopOps } from "./DDesktopOps";
import { DDesktopStage } from "./DDesktopStage";
import { homeStatus } from "./dHomeModel";
import "./local.css";
import "./d.css";
import "./dNavPages.css";
import "./dDesktopShell.css";
import "./dDesktopOps.css";
import "./dDesktopStage.css";
import "./dHome.css";

const defaultFetch: FetchLike = (input, init) => fetch(input, init);

/**
 * How often the page re-checks membership while joined. A peer going quiet while the page stays
 * open must flip the page to the out-of-sync state without waiting for a manual Retry, and the same
 * read runs on window focus / visibility change. Tests inject a short interval through the
 * `statusRefreshMs` prop (or drive the focus event directly).
 */
export const GROUP_STATUS_REFRESH_MS = 20_000;

type MachineOption = {
  key: string;
  id: string;
  name: string;
  online: boolean;
  version: string | null;
  role: string;
  remote: boolean;
};

function initialHash(): string {
  const direct = typeof window === "undefined" ? "" : window.location.hash;
  if (resolveHash(direct, { joined: true }).canonical !== null) return direct === "" ? DEFAULT_LOCAL_HASH : direct;
  const remembered = readRememberedRoute();
  if (remembered !== null && resolveHash(remembered, { joined: true }).canonical !== null) return remembered;
  return DEFAULT_LOCAL_HASH;
}

export function LocalApp({
  session,
  fetchFn: fetchProp,
  statusRefreshMs
}: {
  session: Session;
  fetchFn?: FetchLike;
  /** Membership refresh interval while joined; defaults to {@link GROUP_STATUS_REFRESH_MS}. */
  statusRefreshMs?: number;
}) {
  const C = useAiCopy();
  const [locale] = useLocale();
  const tr = useTr();
  const fetchFn = useMemo(() => fetchProp ?? defaultFetch, [fetchProp]);
  const refreshMs =
    typeof statusRefreshMs === "number" && Number.isFinite(statusRefreshMs) && statusRefreshMs > 0
      ? statusRefreshMs
      : GROUP_STATUS_REFRESH_MS;
  const facts = useMemo(() => localMachineFacts(session), [session]);
  const thisId = facts.id;
  // The reused tab components read these two module signals synchronously on first render.
  noteLocalScope("local");
  enterLocalDoor(thisId);
  useEffect(
    () => () => {
      leaveLocalDoor();
    },
    []
  );

  // ── Membership: hostless status -> derived view (chip/footer/tray/banners) ──────────────────
  // A cached hostless status is shown while the boot read is in flight and kept as the facts a
  // failed read can still name; the 2.2.0 host-shaped cache is never read here.
  const [status, setStatus] = useState<HostlessStatus | null>(() => readCachedHostlessStatus());
  const [checked, setChecked] = useState(false);
  const [readFailed, setReadFailed] = useState(false);
  const [readReason, setReadReason] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [syncError, setSyncError] = useState<string | null>(null);
  const [snapshot, setSnapshot] = useState<LocalSnapshot | null>(null);
  // Settings → 设备与群组: the selected group sub-page (总览/机器/活动) and the overlay state.
  const [groupPage, setGroupPage] = useState<FleetPage>("overview");
  // Advanced → 旧版桌面视图（调试）: the retained 2.2.14 read-only workbench mounts in a full-screen overlay,
  // hidden by default. Closing it returns to the one-task thread.
  const [overlayOpen, setOverlayOpen] = useState(false);
  const [onboarded, setOnboarded] = useState<boolean>(() => readOnboarded());
  const [panel, setPanel] = useState<PanelView | null>(null);
  const [hash, setHash] = useState<string>(() => initialHash());
  const [selectedKey, setSelectedKey] = useState<string>("this");
  const [screenView, setScreenView] = useState<"desktop" | "browser">("desktop");
  const [fleetRead, setFleetRead] = useState<HostlessRead<HostlessFleet> | null>(null);
  const [pendingFleetNavigation, setPendingFleetNavigation] = useState(false);
  const statusFlight = useRef<Promise<GroupStatusModelRead> | null>(null);
  const mountedRef = useRef(true);
  const fleetSeq = useRef(0);
  const mainRef = useRef<HTMLElement | null>(null);

  const view: GroupView = useMemo(
    () => deriveGroupView(status ?? emptyHostlessStatus(), { readFailed, readReason }),
    [status, readFailed, readReason]
  );
  const checking = !checked;
  // A cached status never opens the Fleet reads or a Fleet route until the boot read confirms it:
  // the page's own cache is context, not proof that the group state is still readable.
  const routeJoined = checked && view.routeJoined;
  const hasGroup = routeJoined;
  const onboarding = checked && !readFailed && !onboarded && view.phase === "local-only";
  const groupName = view.groupName;

  const fleetOk = fleetRead !== null && fleetRead.kind === "ok" ? fleetRead.value : null;

  /** One status read at a time: boot, Retry, focus and post-action reads share the in-flight one. */
  const readStatus = useCallback((): Promise<GroupStatusModelRead> => {
    if (statusFlight.current === null) {
      statusFlight.current = readGroupStatusModel(fetchFn).finally(() => {
        statusFlight.current = null;
      });
    }
    return statusFlight.current;
  }, [fetchFn]);

  const loadFleet = useCallback(async () => {
    const seq = ++fleetSeq.current;
    setFleetRead((current) => (current !== null && current.kind === "ok" ? current : null));
    const result = await readHostlessFleet(fetchFn);
    if (seq !== fleetSeq.current || !mountedRef.current) return;
    setFleetRead(result);
  }, [fetchFn]);

  /**
   * Apply one status-model answer. A hostless status is written to the hostless cache; a legacy
   * 2.2.0 host status is bridged to the hostless view shape (never stored as host facts); a failed
   * read keeps the cached status and flips the shell to the named read-failed state, and never
   * triggers Fleet reads.
   */
  const applyModel = useCallback((result: GroupStatusModelRead): HostlessStatus | null => {
    setChecked(true);
    if (result.kind === "failed") {
      setReadFailed(true);
      setReadReason(result.reason);
      return null;
    }
    const next =
      result.kind === "hostless"
        ? result.status
        : hostlessStatusFromLegacy(result.legacy);
    setStatus(next);
    setReadFailed(false);
    setReadReason(null);
    writeCachedHostlessStatus(next);
    if (next.joined && !next.removed && !next.left) {
      setOnboarded(true);
      writeOnboarded(true);
    }
    return next;
  }, []);

  const loadGroup = useCallback(
    async (mode: "initial" | "retry" | "refresh" = "initial") => {
      // A background refresh skips when a read is already in flight; boot/retry ride the same
      // promise instead of opening a second request, so status reads never overlap.
      if (mode === "refresh" && statusFlight.current !== null) return;
      if (mode === "initial") setChecked(false);
      else if (mode === "retry") setRefreshing(true);
      let result: GroupStatusModelRead;
      try {
        result = await readStatus();
      } catch (cause) {
        result = { kind: "failed", reason: cause instanceof Error ? cause.message : String(cause) };
      } finally {
        if (mode === "retry") setRefreshing(false);
      }
      if (!mountedRef.current) return;
      applyModel(result);
    },
    [applyModel, readStatus]
  );

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    void loadGroup("initial");
  }, [loadGroup]);

  // Membership self-refresh while joined: the periodic tick plus window focus / visibility change
  // let a peer going quiet while the page is open flip the shell to out-of-sync with no Retry
  // click. A hidden tab skips ticks, unmount clears the timer and listeners, and the shared
  // in-flight read above keeps a tick from overlapping a foreground refresh.
  useEffect(() => {
    if (!routeJoined) return;
    const visible = () =>
      typeof document === "undefined" || (document.visibilityState !== "hidden" && !document.hidden);
    const timer = window.setInterval(() => {
      if (!visible()) return;
      void loadGroup("refresh");
    }, refreshMs);
    const onFocus = () => {
      if (!visible()) return;
      void loadGroup("refresh");
    };
    const onVisibility = () => {
      if (visible()) void loadGroup("refresh");
    };
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [routeJoined, refreshMs, loadGroup]);

  // The local snapshot only feeds the MCP card and the version fallback; failure is null.
  useEffect(() => {
    let live = true;
    void readLocalSnapshot(fetchFn).then((read) => {
      if (live && read !== null) setSnapshot(read);
    });
    return () => {
      live = false;
    };
  }, [fetchFn]);

  // Fleet reads run only for a confirmed joined machine and never while a status read is failed.
  useEffect(() => {
    if (!routeJoined) {
      fleetSeq.current++;
      setFleetRead(null);
      return;
    }
    void loadFleet();
  }, [routeJoined, view.groupId, loadFleet]);

  const refreshAfterChange = useCallback(async () => {
    let result: GroupStatusModelRead;
    try {
      result = await readStatus();
    } catch (cause) {
      result = { kind: "failed", reason: cause instanceof Error ? cause.message : String(cause) };
    }
    if (!mountedRef.current) return;
    const next = applyModel(result);
    if (next !== null && next.joined && !next.removed && !next.left) {
      void loadFleet();
    }
  }, [applyModel, loadFleet, readStatus]);

  const syncNow = useCallback(async () => {
    if (syncing) return;
    setSyncing(true);
    setSyncError(null);
    const result = await syncGroup(1500, fetchFn);
    if (!mountedRef.current) return;
    if (result.kind !== "ok") {
      setSyncError(result.kind === "unavailable" ? "Group sync is not available on this build." : result.reason);
    }
    await refreshAfterChange();
    if (mountedRef.current) setSyncing(false);
  }, [fetchFn, refreshAfterChange, syncing]);

  // ── Address: one derived route, remembered locally, legacy hashes redirected ────────────────
  const derived = useMemo(() => resolveHash(hash, { joined: routeJoined }), [hash, routeJoined]);
  const route: LocalRoute = derived.route ?? { kind: "home" };
  const canonical = derived.canonical ?? DEFAULT_LOCAL_HASH;

  // Operator-initiated navigation writes the remembered route; auto-follow (P3+) calls
  // `navigate("form", …)` directly and never records the AI's window, so a reload restores the
  // operator's own tab. A canonical settle or Back/Forward does not rewrite the memory either.
  const go = useCallback((next: LocalRoute, mode: "switch" | "enter" = "switch", remember = true) => {
    const nextHash = routeHash(next);
    setHash(nextHash);
    navigate(mode, nextHash);
    if (remember) writeRememberedRoute(nextHash);
  }, []);

  // Browser Back/Forward and in-page anchors: a known fragment moves the page; an unknown one
  // (`#updates`, `#main`) leaves the screen where it is.
  useEffect(() => {
    const onHash = () => {
      const next = window.location.hash;
      const resolved = resolveHash(next, { joined: routeJoined });
      if (!resolved.known || resolved.canonical === null) return;
      setHash(next);
    };
    window.addEventListener("hashchange", onHash);
    window.addEventListener("popstate", onHash);
    return () => {
      window.removeEventListener("hashchange", onHash);
      window.removeEventListener("popstate", onHash);
    };
  }, [routeJoined]);

  useEffect(() => {
    if (!pendingFleetNavigation || !routeJoined) return;
    setPendingFleetNavigation(false);
    setGroupPage("overview");
    go({ kind: "settings", tab: "devices" }, "enter");
  }, [pendingFleetNavigation, routeJoined, go]);

  // A legacy `#fleet/<page>` bookmark lands on 设备与群组 with that group sub-page selected.
  useEffect(() => {
    const resolved = resolveHash(hash, { joined: routeJoined });
    const target = resolved.route;
    if (target?.kind === "settings" && target.tab === "devices" && target.group !== undefined) {
      setGroupPage(target.group);
    }
  }, [hash, routeJoined]);

  // ── Machines: this machine plus the group's machines when joined ────────────────────────────
  const machineOptions = useMemo<MachineOption[]>(() => {
    const options: MachineOption[] = [
      {
        key: "this",
        id: thisId,
        name: facts.name,
        online: !readFailed,
        version: facts.version ?? snapshot?.version ?? null,
        role: view.role !== "" ? (D_ROLE[view.role] ?? view.role) : "",
        remote: false
      }
    ];
    if (!routeJoined || status === null) return options;
    const remote: { id: string; name: string; online: boolean; version: string | null; role: string }[] =
      fleetOk !== null && fleetOk.machines.length > 0
        ? fleetOk.machines.map((machine) => ({
            id: machine.id,
            name: machine.name,
            online: machine.presence === "online",
            version: machine.version,
            role: machine.role ?? "member"
          }))
        : status.members.map((member) => ({
            id: member.id,
            name: member.name,
            online: false,
            version: null,
            role: member.role
          }));
    for (const machine of remote) {
      if (machine.id === thisId || options.some((option) => option.id === machine.id)) continue;
      options.push({
        key: machineKey(machine.id),
        id: machine.id,
        name: machine.name,
        online: machine.online,
        version: machine.version,
        role: machine.role,
        remote: true
      });
    }
    return options;
  }, [thisId, facts.name, facts.version, snapshot, routeJoined, status, fleetOk, view.role, readFailed]);

  // The topbar machine selector is the only machine choice: it survives a settings visit and
  // drives the read-only thread (a remote group machine) or the local machine's fresh reads.
  const effectiveMachine = useMemo<MachineOption>(() => {
    return (
      machineOptions.find((option) => option.key === selectedKey || option.id === selectedKey) ?? machineOptions[0]!
    );
  }, [machineOptions, selectedKey]);

  // A machine that left the group (or an unknown remembered key) falls back to this machine.
  useEffect(() => {
    if (selectedKey !== "this" && !machineOptions.some((option) => option.key === selectedKey)) {
      setSelectedKey("this");
    }
  }, [machineOptions, selectedKey]);

  const contextMachine = effectiveMachine;

  // Settle the address on its canonical spelling once the first membership answer is known: old
  // `#machine/...` / `#fleet/...` / `#access` bookmarks land on their new settings tab or home.
  useEffect(() => {
    if (!checked) return;
    const raw = window.location.hash;
    // An unknown fragment is an in-page anchor, not a route: keep the view and leave the address
    // alone. A known route (or an empty address: first run / remembered route) is settled.
    if (raw !== "" && !derived.known) return;
    const wanted = canonical;
    if (wanted !== hash) setHash(wanted);
    if (wanted !== raw) navigate("form", wanted);
  }, [checked, canonical, derived.known, hash]);

  const selected = effectiveMachine;
  const grant: Grant = useMemo(() => ({ deviceId: selected.id, envelope: null }), [selected.id]);
  // Workbench records belong to this machine only: the local grant stays this device's while a
  // remote machine is selected, and the hook gets `null` so it issues no call at all.
  const workbenchGrant: Grant | null = useMemo(
    () => (selected.remote ? null : { deviceId: thisId, envelope: null }),
    [selected.remote, thisId]
  );
  const device: Device = useMemo(
    () => ({
      id: selected.id,
      name: selected.name,
      online: selected.online,
      version: selected.version,
      last_seen_ms: selected.online ? Date.now() : null,
      ...(selected.remote ? {} : { last_frame_ms: Date.now() })
    }),
    [selected]
  );

  // ── AI operations: one `/events` feed + bounded reads on boot/reconnect (D10: no polling) ────
  // The same connection feeds the Terminal rail and the AI-ops state (task/call/approval/operator/
  // handover/detached frames). `GET /api/local/tasks`, the selected task's document and its
  // approvals are read once on boot and again after a reconnect snapshot or a 409/unknown — never
  // on a timer and never by a heartbeat. The only local timer is the UI clock for elapsed times.
  const live = useLocalFeed(true, undefined, 0);
  const ai = live.ai;
  // Bounded reads are applied into the same reducer state the event stream reduces into. Each
  // read captures `aiVersion` before it starts: if events landed meanwhile they are newer than
  // the read, so the read only fills gaps (list/detail) or is skipped (operator snapshot), and an
  // event frame is never clobbered by a stale boot/reconnect read. There is no polling.
  const { applyAi } = live;
  const versionRef = useRef(live.aiVersion);
  versionRef.current = live.aiVersion;
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(() => readSelectedTaskId());
  const [tasksRead, setTasksRead] = useState<{ state: "connecting" | "ok" | "failed"; detail: string | null }>({
    state: "connecting",
    detail: null
  });
  const [detailRead, setDetailRead] = useState<{
    taskId: string;
    state: "loading" | "ok" | "failed";
    detail: string | null;
  } | null>(null);
  const [connectedClients, setConnectedClients] = useState<number | null>(null);
  const [decidingApprovalId, setDecidingApprovalId] = useState<string | null>(null);
  const [decisionError, setDecisionError] = useState<DDecisionError | null>(null);
  const [pauseBusy, setPauseBusy] = useState(false);
  const [pauseError, setPauseError] = useState<string | null>(null);
  const [clearTestBusy, setClearTestBusy] = useState(false);
  const [clearTestError, setClearTestError] = useState<string | null>(null);
  const [clearTestResult, setClearTestResult] = useState<{
    cleared: number;
    keptRunning: number;
    selectedCleared: boolean;
  } | null>(null);
  const [opsOpen, setOpsOpen] = useState(true);
  // Follow selects the main stage task automatically (3s hysteresis, busy hold). An explicit
  // selection (live-strip card, task picker) pins the task and turns follow off; `恢复跟随` or
  // Esc turns it back on. The stored pin restores a fixed task across reloads while it exists.
  const [follow, setFollow] = useState(() => {
    const pin = readSelectedTaskPin();
    return pin === null || pin !== readSelectedTaskId();
  });
  const [desktopWindow, setDesktopWindow] = useState<AiWindowKind | null>(null);
  const [lockedWindow, setLockedWindow] = useState<AiWindowKind | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [missionOpen, setMissionOpen] = useState(false);
  const [localTools, setLocalTools] = useState<{ tab: DLocalTool; runId: string | null } | null>(null);
  const [filesDirty, setFilesDirty] = useState(false);
  const [filesSeen, setFilesSeen] = useState(false);
  const [terminalSeen, setTerminalSeen] = useState(false);
  const [runsSeen, setRunsSeen] = useState(false);
  const [screenSeen, setScreenSeen] = useState(false);
  const [runsCount, setRunsCount] = useState<number | null>(null);
  const [recordsLoopRunning, setRecordsLoopRunning] = useState(false);
  const [filesLeave, setFilesLeave] = useState<{ token: number; commit: () => void } | null>(null);
  const lastLocalTool = useRef<DLocalTool>("terminal");
  const [windowOpenRequest, setWindowOpenRequest] = useState<{ window: AiWindowKind; nonce: number } | null>(null);
  const [endDialogOpen, setEndDialogOpen] = useState(false);
  const [endBusy, setEndBusy] = useState(false);
  const [endError, setEndError] = useState<string | null>(null);
  const [takeoverBusy, setTakeoverBusy] = useState(false);
  const [takeoverError, setTakeoverError] = useState<string | null>(null);
  const [inflightCalls, setInflightCalls] = useState<AiInflightCall[]>([]);
  const [handbackBusy, setHandbackBusy] = useState(false);
  const [handbackError, setHandbackError] = useState<string | null>(null);
  const [cancellingTrace, setCancellingTrace] = useState<string | null>(null);
  const [cancelError, setCancelError] = useState<{ trace: string; text: string } | null>(null);
  const tasksSeq = useRef(0);
  const taskDetailSeq = useRef(0);
  const approvalsSeq = useRef(0);
  const clientsSeq = useRef(0);
  const selectedTaskIdRef = useRef<string | null>(selectedTaskId);
  selectedTaskIdRef.current = selectedTaskId;
  // A task picked explicitly in the task picker is pinned; an auto-selected task is not.
  const selectionPinnedTaskId = useRef<string | null>(null);
  const pinnedBootstrapped = useRef(false);
  if (!pinnedBootstrapped.current) {
    pinnedBootstrapped.current = true;
    const pin = readSelectedTaskPin();
    selectionPinnedTaskId.current = pin !== null && pin === readSelectedTaskId() ? pin : null;
  }
  const followSwitchedAt = useRef<number | null>(null);
  const hadActiveSelection = useRef(false);
  const lastRecoveries = useRef(live.recoveries);

  const loadTasks = useCallback(async () => {
    const seq = ++tasksSeq.current;
    const startVersion = versionRef.current;
    const readStartedMs = Date.now();
    // A retry from a failed read shows "reading"; a refresh after success keeps the rows until
    // the answer lands (no empty flash).
    setTasksRead((current) => (current.state === "failed" ? { state: "connecting", detail: null } : current));
    const result = await listTasks(fetchFn);
    if (seq !== tasksSeq.current || !mountedRef.current) return;
    if (result.kind !== "ok") {
      setTasksRead({ state: "failed", detail: aiFailureDetail(result, locale) });
      return;
    }
    setTasksRead({ state: "ok", detail: null });
    const fresh = versionRef.current === startVersion;
    const tasks = result.value;
    // The list is authoritative: rows absent from it (cleared test tasks, a retention sweep, a
    // service restart's reset in-memory list) leave the page, unless a live event added them
    // after the read started. Events landing during the read still win over the older rows.
    applyAi((state) => aiReconcileTaskList(state, tasks, readStartedMs, fresh, [selectedTaskIdRef.current]));
  }, [fetchFn, applyAi, locale]);

  const loadOperator = useCallback(async () => {
    const startVersion = versionRef.current;
    const result = await operatorSnapshot(fetchFn);
    if (!mountedRef.current || result.kind !== "ok") return;
    // An event landed since the snapshot was requested: it is newer than this read; skip it.
    if (versionRef.current !== startVersion) return;
    applyAi((state) => aiMergeOperator(state, result.value));
  }, [fetchFn, applyAi]);

  // The AI connection count for the home/topbar states: one bounded read on boot/home entry,
  // reconnect and window focus (never a timer). A failed read keeps the last known count.
  const loadClients = useCallback(async () => {
    const seq = ++clientsSeq.current;
    const result = await readAccessClients(fetchFn);
    if (seq !== clientsSeq.current || !mountedRef.current) return;
    if (result.kind === "ok") {
      setConnectedClients(result.value.clients.filter((client) => client.connected).length);
    }
  }, [fetchFn]);

  const loadTaskDetail = useCallback(
    async (taskId: string) => {
      const seq = ++taskDetailSeq.current;
      const startVersion = versionRef.current;
      setDetailRead((current) =>
        current !== null && current.taskId === taskId && current.state === "ok"
          ? current
          : { taskId, state: "loading", detail: null }
      );
      const result = await getTask(taskId, fetchFn);
      if (seq !== taskDetailSeq.current || !mountedRef.current) return;
      if (result.kind !== "ok") {
        // A detail read that 404s means the record is gone (for example a test task cleared from
        // another page or a retention sweep): drop it from local state and re-read the list so
        // the selection cannot point at a removed task. Other failures are left to the existing
        // reconnect/refresh paths.
        if (result.code === "task_unknown" || result.code === "not_available") {
          setDetailRead(null);
          applyAi((state) => aiRemoveTasks(state, [taskId]));
          if (selectedTaskIdRef.current === taskId) {
            setSelectedTaskId(null);
            writeSelectedTaskId(null);
            selectionPinnedTaskId.current = null;
            writeSelectedTaskPin(null);
            setFollow(true);
            followSwitchedAt.current = null;
            setLockedWindow(null);
          }
          void loadTasks();
          return;
        }
        setDetailRead({ taskId, state: "failed", detail: aiFailureDetail(result, locale) });
        return;
      }
      setDetailRead({ taskId, state: "ok", detail: null });
      const fresh = versionRef.current === startVersion;
      applyAi((state) => (fresh ? aiMergeTaskRead(state, result.value.task) : aiMergeTaskReadUnderEvents(state, result.value.task)));
    },
    [fetchFn, applyAi, loadTasks, locale]
  );

  const loadApprovals = useCallback(
    async (taskId: string | null) => {
      const seq = ++approvalsSeq.current;
      const startVersion = versionRef.current;
      const result = await listApprovals(taskId ?? undefined, fetchFn);
      if (seq !== approvalsSeq.current || !mountedRef.current || result.kind !== "ok") return;
      const incoming = [...result.value.pending, ...result.value.recent];
      const fresh = versionRef.current === startVersion;
      applyAi((state) => {
        if (fresh) return aiMergeApprovals(state, incoming);
        // Event frames own decisions and expiry; the read only adds approval ids not yet delivered.
        const missing = incoming.filter((approval) => state.approvals[approval.approvalId] === undefined);
        return missing.length > 0 ? aiMergeApprovals(state, missing) : state;
      });
    },
    [fetchFn, applyAi]
  );

  useEffect(() => {
    if (!onboarded) return;
    void loadTasks();
    void loadOperator();
  }, [loadTasks, loadOperator, onboarded]);

  // The connected-AI count is read on home entry (covers returning from AI 接入 after
  // connecting), on reconnect and on window focus — never on a timer. A failed read keeps the
  // last known count; the next event-driven read corrects it.
  useEffect(() => {
    if (!onboarded || route.kind !== "home") return;
    void loadClients();
  }, [onboarded, route.kind, loadClients]);

  useEffect(() => {
    if (!onboarded) return;
    const onFocus = () => {
      if (route.kind === "home") void loadClients();
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [onboarded, route.kind, loadClients]);

  // A reconnect snapshot is the cue to reread bounded state; nothing here runs on a timer.
  useEffect(() => {
    if (live.recoveries <= lastRecoveries.current) return;
    lastRecoveries.current = live.recoveries;
    void loadTasks();
    void loadOperator();
    void loadClients();
    if (selectedTaskId !== null) {
      void loadTaskDetail(selectedTaskId);
      void loadApprovals(selectedTaskId);
    }
  }, [live.recoveries, loadTasks, loadOperator, loadClients, loadTaskDetail, loadApprovals, selectedTaskId]);

  // Explicit task selection is boot for that task's document and pending approvals (one read each).
  useEffect(() => {
    setDecisionError(null);
    setPauseError(null);
    if (selectedTaskId === null) return;
    void loadTaskDetail(selectedTaskId);
    void loadApprovals(selectedTaskId);
  }, [selectedTaskId, loadTaskDetail, loadApprovals]);

  // Remote machines are read-only observation: task summaries are pushed over the group stream
  // (bounded `/api/group/tasks` only on reconnect/error), observation frames come from
  // `/api/group/observe`, and every control that changes a task is absent for a remote target.
  const remoteEnabled = onboarded && routeJoined && selected.remote && selected.id !== thisId;
  const remote = useRemoteObserve({ targetId: selected.remote ? selected.id : null, enabled: remoteEnabled, fetchFn });
  const remoteSelectedBase = remote.selectedTaskId !== null ? remote.tasks.find((task) => task.id === remote.selectedTaskId) ?? null : null;
  useEffect(() => {
    if (!remoteEnabled || remote.tasksState !== "ok") return;
    const current = remote.selectedTaskId;
    if (current !== null && remote.tasks.some((task) => task.id === current)) return;
    const pick = remote.tasks.find((task) => task.state === "running" || task.state === "handed_over") ?? remote.tasks[0] ?? null;
    if ((pick?.id ?? null) !== current) remote.selectTask(pick?.id ?? null);
  }, [remoteEnabled, remote.tasksState, remote.tasks, remote.selectedTaskId, remote.selectTask]);

  const selectedTask = selectedTaskId !== null ? ai.tasks[selectedTaskId] ?? null : null;
  const remoteTask = remoteSelectedBase !== null ? overlayRemoteTask(remoteSelectedBase, remote.observe, remote.approvals) : null;
  const pendingApprovals = useMemo(
    () => (selected.remote ? remote.approvals.filter((approval) => approval.state === "pending") : aiPendingApprovals(ai, selectedTaskId)),
    [selected.remote, remote.approvals, ai, selectedTaskId]
  );

  const selectTask = useCallback(
    (taskId: string | null) => {
      if (selected.remote) {
        remote.selectTask(taskId);
        setFollow(true);
        setLockedWindow(null);
        return;
      }
      setSelectedTaskId(taskId);
      writeSelectedTaskId(taskId);
      selectionPinnedTaskId.current = taskId;
      writeSelectedTaskPin(taskId);
      // An explicit pick pins the task (fixed stage); `恢复跟随` resumes automatic main-stage
      // selection. A cleared selection returns to follow.
      setFollow(taskId === null);
      followSwitchedAt.current = null;
      if (taskId !== null) hadActiveSelection.current = true;
      setLockedWindow(null);
    },
    [selected.remote, remote.selectTask]
  );

  const onDecide = useCallback(
    async (approval: AiApproval, decision: "allow_once" | "deny") => {
      if (decidingApprovalId !== null) return;
      setDecidingApprovalId(approval.approvalId);
      setDecisionError(null);
      const result = await decideApproval(approval.approvalId, decision, fetchFn);
      if (!mountedRef.current) return;
      setDecidingApprovalId(null);
      if (result.kind === "ok") {
        const value = result.value;
        // A 200 is applied optimistically so the pending card leaves at once and the decision
        // appears in 处理记录; the pushed event/next read confirms the same state. No re-read.
        applyAi((state) => {
          const existing = state.approvals[approval.approvalId] ?? approval;
          const nextApproval: AiApproval = {
            ...existing,
            state: value.state,
            decidedAtMs: value.decidedAtMs ?? Date.now(),
            decision
          };
          const tasks = { ...state.tasks };
          const taskId = value.taskId ?? approval.taskId;
          const task = taskId !== null ? tasks[taskId] : undefined;
          if (task !== undefined) {
            tasks[task.id] = {
              ...task,
              calls: task.calls.map((call) => {
                const bound =
                  call.trace === (value.call ?? approval.call) ||
                  (call.approvalId !== null && call.approvalId === approval.approvalId);
                if (!bound) return call;
                return decision === "allow_once"
                  ? { ...call, rawState: "running", approvalId: approval.approvalId }
                  : { ...call, rawState: "denied", reason: "approval_denied", approvalId: approval.approvalId };
              })
            };
          }
          const approvalOrder = state.approvalOrder.includes(approval.approvalId)
            ? state.approvalOrder
            : [approval.approvalId, ...state.approvalOrder].slice(0, 64);
          return { ...state, approvals: { ...state.approvals, [approval.approvalId]: nextApproval }, approvalOrder, tasks };
        });
        return;
      }
      const code = result.code;
      if (code === "timeout" || code === "network") {
        // The outcome is unknown: one bounded reconcile read, never an automatic resend.
        setDecisionError({ approvalId: approval.approvalId, decision, text: C.unknownResult, retry: true });
        void loadApprovals(selectedTaskId);
      } else if (
        code === "approval_not_pending" ||
        code === "approval_expired" ||
        code === "approval_cancelled" ||
        code === "approval_unknown"
      ) {
        const text =
          code === "approval_not_pending"
            ? C.alreadyHandled
            : code === "approval_expired"
              ? C.expiredShort
              : code === "approval_cancelled"
                ? C.cancelledShort
                : C.unavailable;
        setDecisionError({ approvalId: approval.approvalId, decision, text, retry: false });
        void loadApprovals(selectedTaskId);
      } else {
        setDecisionError({
          approvalId: approval.approvalId,
          decision,
          text: aiActionFailure(result, C, locale),
          retry: true
        });
      }
    },
    [decidingApprovalId, fetchFn, applyAi, loadApprovals, selectedTaskId, C, locale]
  );

  // ── Onboarding / group / address helpers ──────────────────────────────────────────────────
  useEffect(() => {
    const settingsLabel = (tab: SettingsTab): string =>
      tab === "access"
        ? tr("AI 接入", "AI access")
        : tab === "update"
          ? tr("更新", "Update")
          : tab === "devices"
            ? tr("设备与群组", "Devices & groups")
            : tr("高级", "Advanced");
    document.title = onboarding
      ? C.titleSetup
      : route.kind === "records"
        ? `${tr("操作档案", "Records")} · Summrise`
        : route.kind === "settings"
          ? `${settingsLabel(route.tab)} · ${tr("设置", "Settings")} · Summrise`
          : C.titleWorkbench;
  }, [onboarding, route, locale, C, tr]);

  const localEndpoint = status?.mcp.local ?? snapshot?.mcpEndpoint ?? `${window.location.origin}/mcp`;
  const groupEndpoint = status?.mcp.group ?? `${window.location.origin}/mcp/all`;
  const openPanel = (view: PanelView) => {
    setPanel(view);
  };
  const leaveGroupView = () => {
    setPanel(null);
    void refreshAfterChange();
    go({ kind: "settings", tab: "devices" }, "enter");
  };
  // The topbar machine selector: a remote group machine opens its read-only thread on the
  // workbench; this machine returns to the local thread.
  const selectMachine = (key: string) => {
    setSelectedKey(key);
    if (route.kind !== "home") go({ kind: "home" }, "enter");
  };
  // Group overview/machines rows open that machine's thread (remote = read-only observation).
  const openMachine = (id: string) => {
    setSelectedKey(id === thisId ? "this" : machineKey(id));
    if (route.kind !== "home") go({ kind: "home" }, "enter");
  };
  const useAlone = () => {
    writeOnboarded(true);
    setOnboarded(true);
    go({ kind: "home" }, "enter");
  };
  const openBannerAction = (banner: HostlessBanner) => {
    switch (banner.action) {
      case "retry":
        void loadGroup("retry");
        return;
      case "sync":
        void syncNow();
        return;
      case "recovery":
        openPanel("recovery");
        return;
      case "accept":
        openPanel(view.recoveryPendingAcceptance && view.pendingAcceptance.length === 0 ? "recovery" : "proposals");
        return;
      case "join":
        openPanel("join");
        return;
      case "create":
        openPanel("create");
        return;
      default:
        return;
    }
  };
  const bannerBusy = (banner: HostlessBanner): boolean =>
    banner.action === "retry" ? refreshing : banner.action === "sync" ? syncing : false;

  // ── AI task + observation wiring ───────────────────────────────────────────────────────────
  const taskForPage = selected.remote ? remoteTask : selectedTask;
  // Local-only workbench records linkage: one list seed + the selected task's search, refreshed on
  // Retry; a remote selection passes a null grant and the hook calls nothing. Records are written
  // only by the AI through MCP, so the workbench has no save path.
  const workbenchRecords = useWorkbenchRecords({
    grant: workbenchGrant,
    remote: selected.remote,
    task: taskForPage
  });
  const taskView = useMemo(
    () => (taskForPage !== null ? aiTaskView(taskForPage, { nowMs, approvals: pendingApprovals }) : null),
    [taskForPage, nowMs, pendingApprovals]
  );
  const history = useMemo(() => {
    const list = Object.values(ai.approvals).filter(
      (approval) =>
        approval.state !== "pending" &&
        (selectedTaskId === null || approval.taskId === null || approval.taskId === selectedTaskId)
    );
    return list
      .sort((left, right) => (right.decidedAtMs ?? right.createdAtMs ?? 0) - (left.decidedAtMs ?? left.createdAtMs ?? 0))
      .slice(0, 5);
  }, [ai.approvals, selectedTaskId]);
  const recentTasks = useMemo(() => aiRecentTasks(ai, 4), [ai]);
  const pageRecentTasks = useMemo(
    () => (selected.remote ? remote.tasks.filter((task) => task.id !== remote.selectedTaskId) : recentTasks),
    [selected.remote, remote.tasks, remote.selectedTaskId, recentTasks]
  );
  // All known tasks newest first: the desktop live strip, idle recent list and follow selection
  // read this one list (local device tasks, or the read-only group list on a remote machine).
  const localAllTasks = useMemo(() => aiTasksNewestFirst(ai), [ai]);
  const desktopTasks = selected.remote ? remote.tasks : localAllTasks;
  const localRunningTasks = useMemo(() => desktopRunningTasks(localAllTasks), [localAllTasks]);
  // Bounded client-side live tails (C1b): at most three non-main running tasks each hold one
  // observe stream and keep only the newest output line. Never opens a stream per history row.
  const tailTargets = useMemo(
    () => (selected.remote ? [] : localRunningTasks.filter((task) => task.id !== selectedTaskId).slice(0, 3)),
    [selected.remote, localRunningTasks, selectedTaskId]
  );
  const tails = useTaskTails({ targets: tailTargets, enabled: onboarded && !selected.remote });
  const remoteHistory = useMemo(
    () =>
      remote.approvals
        .filter((approval) => approval.state !== "pending")
        .sort((left, right) => (right.decidedAtMs ?? 0) - (left.decidedAtMs ?? 0))
        .slice(0, 5),
    [remote.approvals]
  );
  const pageHistory = selected.remote ? remoteHistory : history;
  const liveStatus = aiLiveStatus(taskForPage, ai.operatorPaused, selected.remote);
  const pausedForTask = taskForPage !== null && (taskForPage.paused || (!selected.remote && ai.operatorPaused));
  const feedLive = live.state === "live";
  const feedConnecting = live.state === "connecting";
  const feedEverLive = live.everLive;
  const observeEnabled = onboarded && !selected.remote && observeWanted(taskForPage, false, true);
  const observe = useTaskObserve({ taskId: taskForPage?.id ?? null, enabled: observeEnabled });
  const pageObservation = selected.remote ? remote.observe : observe.state;
  const pageObserveRetry = selected.remote ? remote.retryObserve : observe.retry;
  const [observeLiveSinceMs, setObserveLiveSinceMs] = useState<number | null>(null);
  useEffect(() => {
    if (pageObservation.phase === "live") setObserveLiveSinceMs((current) => current ?? Date.now());
    else setObserveLiveSinceMs(null);
  }, [pageObservation.phase, taskForPage?.id]);

  // Main-stage selection. With follow on, desktopFollowTarget picks the task the AI is working
  // on (running call / recent observation / newest activity) and keeps a busy stage stable for
  // at least 3s; an explicit pin (follow off) is left alone. A fresh load with no running task
  // shows the idle state instead of restoring yesterday's ended task; a task that ends while
  // the page is open keeps its final frame (the ended card) until another task starts.
  useEffect(() => {
    if (tasksRead.state !== "ok" || selected.remote) return;
    if (follow) {
      const current = selectedTaskId !== null ? ai.tasks[selectedTaskId] ?? null : null;
      const currentBusy =
        current !== null &&
        (aiCurrentCallView(taskView)?.state === "running" ||
          (pageObservation.updatedAtMs !== null && nowMs - pageObservation.updatedAtMs < 3000));
      const next = desktopFollowTarget({
        selectedTaskId,
        tasks: localAllTasks,
        follow: true,
        nowMs,
        switchedAtMs: followSwitchedAt.current,
        currentBusy
      });
      if (next.changed && next.taskId !== null && next.taskId !== selectedTaskId) {
        followSwitchedAt.current = next.switchedAtMs;
        selectionPinnedTaskId.current = null;
        writeSelectedTaskPin(null);
        setSelectedTaskId(next.taskId);
        writeSelectedTaskId(next.taskId);
        return;
      }
      if (next.changed && next.switchedAtMs !== null) followSwitchedAt.current = next.switchedAtMs;
    } else if (selectionPinnedTaskId.current !== null && ai.tasks[selectionPinnedTaskId.current] === undefined) {
      // The pinned task is gone (device restart / retention): fall back to following.
      selectionPinnedTaskId.current = null;
      writeSelectedTaskPin(null);
      setFollow(true);
      return;
    }
    const current = selectedTaskId !== null ? ai.tasks[selectedTaskId] ?? null : null;
    if (current === null) return;
    const active = current.state === "running" || current.state === "handed_over";
    if (active) {
      hadActiveSelection.current = true;
      return;
    }
    if (localRunningTasks.length === 0 && !hadActiveSelection.current) {
      // Fresh load, nothing running: idle (recent tasks), not a stale ended stage.
      setSelectedTaskId(null);
      writeSelectedTaskId(null);
    }
  }, [
    tasksRead.state,
    selected.remote,
    follow,
    selectedTaskId,
    ai,
    taskView,
    pageObservation.updatedAtMs,
    nowMs,
    localAllTasks,
    localRunningTasks.length
  ]);

  const taskWindows = useMemo(() => (taskForPage !== null ? aiTaskWindows(taskForPage) : []), [taskForPage]);
  const windowTabs: AiWindowKind[] = taskForPage !== null ? taskWindows : [];
  // Desktop main window: Run is the default hero; clicking a window tab or the Dock switches
  // the view only (never the task pin/follow state). Reset when the selected task changes.
  const desktopFocusedWindow: AiWindowKind =
    desktopWindow !== null && (desktopWindow === "runs" || windowTabs.includes(desktopWindow)) ? desktopWindow : "runs";
  useEffect(() => {
    setDesktopWindow(null);
  }, [taskForPage?.id]);
  const desktopTasksState = selected.remote
    ? remote.tasksState === "idle"
      ? "connecting"
      : remote.tasksState
    : tasksRead.state;
  const desktopStatus = useMemo(
    () =>
      desktopTopbarStatus({
        tasks: desktopTasks,
        selected: taskForPage,
        feedLive,
        tasksState: desktopTasksState,
        remote: selected.remote,
        locale
      }),
    [desktopTasks, taskForPage, feedLive, desktopTasksState, selected.remote, locale]
  );
  const followTarget = useMemo(
    () => (taskForPage !== null ? aiFollowTarget(taskForPage, taskForPage.calls, follow ? null : lockedWindow) : null),
    [taskForPage, follow, lockedWindow]
  );
  const defaultWindow = taskForPage !== null ? aiDefaultWindow(taskForPage) : "browser";
  const focusedWindow: AiWindowKind =
    taskForPage !== null
      ? follow
        ? followTarget?.window ?? defaultWindow
        : lockedWindow ?? defaultWindow
      : "terminal";

  // The only local timer is the UI clock for elapsed times / countdowns; it issues no request.
  // It runs whenever any task is active (the live strip and follow need the current time), and
  // stops in idle/ended views.
  const anyRunningTask = desktopRunningTasks(desktopTasks).length > 0;
  useEffect(() => {
    if (!anyRunningTask && (taskForPage === null || taskForPage.state !== "running")) return;
    setNowMs(Date.now());
    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [anyRunningTask, taskForPage]);

  // An approval past its TTL is reconciled once with one bounded approvals read (never polled,
  // never re-sent): the pending card turns expired and the read records the decided/expired row.
  const expiredReconciled = useRef<Set<string>>(new Set());
  useEffect(() => {
    if (!onboarded || selectedTaskId === null) return;
    const overdue = pendingApprovals.filter(
      (approval) =>
        approval.state === "pending" &&
        approval.expiresAtMs !== null &&
        approval.expiresAtMs <= nowMs &&
        !expiredReconciled.current.has(approval.approvalId)
    );
    if (overdue.length === 0) return;
    for (const approval of overdue) expiredReconciled.current.add(approval.approvalId);
    void loadApprovals(selectedTaskId);
  }, [nowMs, pendingApprovals, selectedTaskId, loadApprovals, onboarded]);

  // Mission Control / end dialog belong to the selected running task only.
  useEffect(() => {
    if (taskForPage === null || taskForPage.state !== "running") setMissionOpen(false);
  }, [taskForPage]);

  // ── Pause / takeover / handback / end / cancel ─────────────────────────────────────────────
  const applyTaskPatch = useCallback(
    (taskId: string, patch: Partial<AiTask>) => {
      applyAi((state) => {
        const task = state.tasks[taskId];
        if (task === undefined) return state;
        return { ...state, tasks: { ...state.tasks, [taskId]: { ...task, ...patch } } };
      });
    },
    [applyAi]
  );

  const runPause = useCallback(
    async (scope: "all" | "task", taskId: string | null, pausedState: boolean) => {
      if (pauseBusy || taskForPage === null || taskForPage.state !== "running") return;
      setPauseBusy(true);
      setPauseError(null);
      const result = await pauseTaskApi(scope, taskId, pausedState, fetchFn);
      if (!mountedRef.current) return;
      setPauseBusy(false);
      if (result.kind === "ok") {
        applyAi((state) => {
          if (scope === "all") {
            const operatorPaused = result.value.operatorPaused ?? pausedState;
            const pausedTasks = operatorPaused ? state.pausedTasks : {};
            return { ...state, operatorPaused, pausedTasks };
          }
          const target = taskId !== null ? state.tasks[taskId] : undefined;
          if (target === undefined) return state;
          return { ...state, tasks: { ...state.tasks, [target.id]: { ...target, paused: result.value.paused ?? pausedState } } };
        });
        return;
      }
      setPauseError(C.pauseFailed);
      if (
        result.code === "task_unknown" ||
        result.code === "task_ended" ||
        result.code === "task_handed_over" ||
        result.code === "timeout" ||
        result.code === "network"
      ) {
        void loadTaskDetail(taskForPage.id);
        void loadTasks();
        void loadOperator();
      }
    },
    [pauseBusy, taskForPage, fetchFn, applyAi, loadTaskDetail, loadTasks, loadOperator]
  );
  const resumePausedTask = useCallback(() => {
    if (taskForPage === null) return;
    if (ai.operatorPaused) return runPause("all", null, false);
    return runPause("task", taskForPage.id, false);
  }, [taskForPage, ai.operatorPaused, runPause]);
  const toggleOperatorPause = useCallback(() => {
    if (taskForPage === null) return;
    if (pausedForTask) return resumePausedTask();
    return runPause("all", null, true);
  }, [taskForPage, pausedForTask, resumePausedTask, runPause]);

  const takeoverBusyRef = useRef(false);
  const setTakeoverBusyBoth = useCallback((value: boolean) => {
    takeoverBusyRef.current = value;
    setTakeoverBusy(value);
  }, []);
  const attemptTakeover = useCallback(async () => {
    if (taskForPage === null || taskForPage.state !== "running" || takeoverBusyRef.current) return;
    setTakeoverBusyBoth(true);
    setTakeoverError(null);
    const result = await takeoverApi(taskForPage.id, undefined, fetchFn);
    if (!mountedRef.current) return;
    setTakeoverBusyBoth(false);
    if (result.kind === "ok") {
      applyTaskPatch(result.value.taskId, {
        state: "handed_over",
        paused: false,
        handedOverAtMs: result.value.handedOverAtMs ?? Date.now(),
        updatedAtMs: Date.now()
      });
      setInflightCalls([]);
      setMissionOpen(false);
      setEndDialogOpen(false);
      return;
    }
    if (result.code === "calls_in_flight") {
      setInflightCalls(result.calls ?? []);
      setTakeoverError(null);
      return;
    }
    setInflightCalls([]);
    setTakeoverError(aiActionFailure(result, C, locale));
    if (
      result.code === "timeout" ||
      result.code === "network" ||
      result.code === "task_unknown" ||
      result.code === "task_ended" ||
      result.code === "task_handed_over" ||
      result.code === "handover_busy" ||
      result.code === "no_handover_sessions"
    ) {
      void loadTaskDetail(taskForPage.id);
      void loadTasks();
      void loadOperator();
    }
  }, [taskForPage, fetchFn, applyTaskPatch, setTakeoverBusyBoth, loadTaskDetail, loadTasks, loadOperator, C, locale]);

  const onTakeover = useCallback(() => {
    setInflightCalls([]);
    void attemptTakeover();
  }, [attemptTakeover]);

  const onCancelInflightTakeover = useCallback(async () => {
    if (taskForPage === null || taskForPage.state !== "running" || takeoverBusyRef.current) return;
    if (inflightCalls.length === 0) return;
    setTakeoverBusyBoth(true);
    setTakeoverError(null);
    for (const call of inflightCalls) {
      const result = await cancelCall(call.trace, fetchFn);
      if (!mountedRef.current) return;
      if (result.kind !== "ok") {
        setTakeoverBusyBoth(false);
        setTakeoverError(`${C.cancelCallFailed} · ${aiActionFailure(result, C, locale)}`);
        return;
      }
    }
    setInflightCalls([]);
    setTakeoverBusyBoth(false);
    await attemptTakeover();
  }, [taskForPage, inflightCalls, fetchFn, setTakeoverBusyBoth, attemptTakeover, C, locale]);

  const onWaitRetryTakeover = useCallback(() => {
    setInflightCalls([]);
    void attemptTakeover();
  }, [attemptTakeover]);

  const onHandback = useCallback(async () => {
    if (handbackBusy || taskForPage === null || taskForPage.state !== "handed_over") return;
    setHandbackBusy(true);
    setHandbackError(null);
    const result = await handbackApi(taskForPage.id, undefined, fetchFn);
    if (!mountedRef.current) return;
    setHandbackBusy(false);
    if (result.kind === "ok") {
      applyTaskPatch(result.value.taskId, {
        state: "running",
        paused: false,
        handedOverAtMs: null,
        updatedAtMs: Date.now()
      });
      return;
    }
    setHandbackError(aiActionFailure(result, C, locale));
    if (
      result.code === "timeout" ||
      result.code === "network" ||
      result.code === "task_not_handed_over" ||
      result.code === "task_ended" ||
      result.code === "task_unknown" ||
      result.code === "no_handover_sessions"
    ) {
      void loadTaskDetail(taskForPage.id);
      void loadTasks();
    }
  }, [handbackBusy, taskForPage, fetchFn, applyTaskPatch, loadTaskDetail, loadTasks, C, locale]);

  const confirmEnd = useCallback(
    async (outcome: "completed" | "aborted", reason: string) => {
      if (endBusy || taskForPage === null) return;
      setEndBusy(true);
      setEndError(null);
      const trimmed = reason.trim();
      // A real runtime refuses to end a task that is still running and neither paused nor
      // handed over (`task_not_paused`: "pause the task before ending it, or take it over
      // first"). Ending is an explicit operator decision, so pause this task first.
      if (taskForPage.state === "running" && !pausedForTask) {
        const paused = await pauseTaskApi("task", taskForPage.id, true, fetchFn);
        if (!mountedRef.current) return;
        if (paused.kind !== "ok") {
          setEndBusy(false);
          setEndError(aiActionFailure(paused, C, locale));
          return;
        }
        applyTaskPatch(taskForPage.id, { paused: true, updatedAtMs: Date.now() });
      }
      const result = await endTaskApi(taskForPage.id, outcome, trimmed === "" ? undefined : trimmed, fetchFn);
      if (!mountedRef.current) return;
      setEndBusy(false);
      if (result.kind === "ok") {
        applyTaskPatch(result.value.taskId, {
          state: result.value.state,
          endedAtMs: result.value.endedAtMs ?? Date.now(),
          reason: result.value.reason,
          updatedAtMs: Date.now()
        });
        setEndDialogOpen(false);
        setMissionOpen(false);
        return;
      }
      setEndError(aiActionFailure(result, C, locale));
      if (result.code === "calls_in_flight") {
        const names = (result.calls ?? []).map((call) => call.tool || call.trace).filter((name) => name !== "");
        if (names.length > 0) setEndError(`${aiActionFailure(result, C, locale)}${C.endWaitNames(names.join(locale === "zh" ? "、" : ", "))}`);
        void loadTaskDetail(taskForPage.id);
        void loadOperator();
        return;
      }
      if (
        result.code === "timeout" ||
        result.code === "network" ||
        result.code === "task_ended" ||
        result.code === "task_unknown" ||
        result.code === "task_handed_over"
      ) {
        void loadTaskDetail(taskForPage.id);
        void loadTasks();
      }
    },
    [endBusy, taskForPage, pausedForTask, applyTaskPatch, fetchFn, loadTaskDetail, loadOperator, loadTasks, C, locale]
  );

  const onCancelCall = useCallback(
    async (trace: string) => {
      if (cancellingTrace !== null) return;
      setCancellingTrace(trace);
      setCancelError(null);
      const result = await cancelCall(trace, fetchFn);
      if (!mountedRef.current) return;
      setCancellingTrace(null);
      if (result.kind === "ok") {
        if (result.value.cancelled || result.value.state === "cancelled") {
          applyAi((state) => {
            const tasks = { ...state.tasks };
            for (const id of Object.keys(tasks)) {
              const task = tasks[id]!;
              if (!task.calls.some((call) => call.trace === trace)) continue;
              tasks[id] = {
                ...task,
                calls: task.calls.map((call) =>
                  call.trace === trace ? { ...call, rawState: "cancelled", endedAtMs: Date.now(), reason: "operator_cancelled" } : call
                )
              };
              break;
            }
            return { ...state, tasks };
          });
        }
        return;
      }
      setCancelError({ trace, text: aiActionFailure(result, C, locale) });
      if ((result.code === "timeout" || result.code === "network" || result.code === "call_unknown") && taskForPage !== null) {
        void loadTaskDetail(taskForPage.id);
      }
    },
    [cancellingTrace, fetchFn, applyAi, taskForPage, loadTaskDetail, C, locale]
  );

  // ── Window focus, follow/lock, Mission Control and keyboard shortcuts ──────────────────────
  const focusWindow = useCallback(
    (window: AiWindowKind) => {
      setMissionOpen(false);
      if (taskForPage !== null && !selected.remote) {
        setFollow(false);
        setLockedWindow(window);
      }
      if (window === "browser") setScreenView("browser");
      else if (window === "screen") setScreenView("desktop");
      // View-only: the stage switches windows in place (the old per-window page routes are gone).
      setDesktopWindow(window);
    },
    [taskForPage, selected.remote]
  );
  const onToggleFollow = useCallback(() => {
    if (selected.remote) return;
    const next = !follow;
    if (next) {
      selectionPinnedTaskId.current = null;
      writeSelectedTaskPin(null);
      setLockedWindow(null);
      followSwitchedAt.current = null;
    } else if (selectedTaskId !== null) {
      selectionPinnedTaskId.current = selectedTaskId;
      writeSelectedTaskPin(selectedTaskId);
    }
    setFollow(next);
  }, [follow, selected.remote, selectedTaskId]);

  // Local tools are the machine's own interactive surface, outside the task window strip. They
  // stay in the right-side drawer at the page root (the one-task thread stays read-only; no live view).
  // Closing the drawer or leaving the Files tab must not unmount a dirty editor. A clean page
  // leaves immediately; a dirty one gets the same discard question Files uses for its own actions.
  const leaveLocalFiles = useCallback(
    (commit: () => void) => {
      if (localTools !== null && localTools.tab === "files" && filesDirty) {
        setFilesLeave((previous) => ({ token: (previous?.token ?? 0) + 1, commit }));
        return;
      }
      commit();
    },
    [localTools, filesDirty]
  );
  const openLocalTool = useCallback(
    (tab: DLocalTool, options?: { runId?: string | null }) => {
      if (selected.remote) return;
      const handedOver = taskForPage?.state === "handed_over";
      const preferred = tab === "terminal" && options === undefined ? lastLocalTool.current : tab;
      const resolved: DLocalTool = handedOver && preferred === "terminal"
        ? (lastLocalTool.current !== "terminal" ? lastLocalTool.current : "files")
        : preferred;
      leaveLocalFiles(() => {
        lastLocalTool.current = resolved;
        setMissionOpen(false);
        setLocalTools({ tab: resolved, runId: resolved === "runs" ? (options?.runId ?? null) : null });
      });
    },
    [selected.remote, taskForPage?.state, leaveLocalFiles]
  );
  const selectLocalTool = useCallback(
    (tab: DLocalTool) => {
      if (taskForPage?.state === "handed_over" && tab === "terminal") return;
      if (localTools === null || localTools.tab === tab) {
        lastLocalTool.current = tab;
        return;
      }
      leaveLocalFiles(() => {
        lastLocalTool.current = tab;
        setLocalTools((previous) => {
          if (previous === null || previous.tab === tab) return previous;
          return { tab, runId: tab === "runs" ? previous.runId : null };
        });
      });
    },
    [taskForPage?.state, localTools, leaveLocalFiles]
  );
  const closeLocalTools = useCallback(
    () => leaveLocalFiles(() => setLocalTools(null)),
    [leaveLocalFiles]
  );

  // Keep each visited local-tools tab mounted (hidden while another tab is active) so a tab switch
  // preserves the Files draft/folder, attached Terminal sessions, Runs selection and Screen
  // picture. A fresh drawer starts with only the requested tab mounted, so opening Terminal alone
  // makes no file or run-history reads. Hidden Terminal/Screen stop their own feeds/timers via
  // `visible`/`hidden`; Runs only ever reads on mount, device change or an explicit refresh.
  useEffect(() => {
    if (localTools === null) {
      setFilesSeen(false);
      setTerminalSeen(false);
      setRunsSeen(false);
      setScreenSeen(false);
      setRunsCount(null);
      setFilesLeave(null);
      return;
    }
    if (localTools.tab === "files") setFilesSeen(true);
    else if (localTools.tab === "terminal") setTerminalSeen(true);
    else if (localTools.tab === "runs") setRunsSeen(true);
    else if (localTools.tab === "screen") setScreenSeen(true);
  }, [localTools]);
  const openTaskRun = useCallback(() => {
    if (taskForPage === null || selected.remote) return;
    focusWindow("runs");
    setWindowOpenRequest((previous) => ({ window: "runs", nonce: (previous?.nonce ?? 0) + 1 }));
  }, [taskForPage, selected.remote, focusWindow]);
  const loadRunRecord = useCallback(
    async (runId: string): Promise<RunRecord> =>
      JSON.parse(await callTool(grant, "runs.get", { id: runId })) as RunRecord,
    [grant]
  );
  useEffect(() => {
    if (taskForPage === null || selected.remote) setLocalTools(null);
    else if (taskForPage.state === "handed_over") {
      setLocalTools((previous) => (previous !== null && previous.tab === "terminal" ? { ...previous, tab: "files" } : previous));
    }
  }, [taskForPage?.id, taskForPage?.state, selected.remote]);
  // Group pages are the 设备与群组 settings tab's group sub-pages (read-only observation).
  const goFleet = (page: FleetPage, mode: "switch" | "enter" = "switch") => {
    if (!routeJoined) return;
    setMissionOpen(false);
    setEndDialogOpen(false);
    setGroupPage(page);
    go({ kind: "settings", tab: "devices" }, mode);
  };

  // Global keyboard: Esc closes the topmost overlay first; with no overlay open on the desktop
  // workbench it restores follow when the stage is fixed (DESIGN-SPEC §6.2). Esc never pauses,
  // takes over or changes a task. The old Alt+M / Alt+1..3 window shortcuts are gone with the
  // pannable-window model (the stage is view-only; window tabs and the Dock switch views).
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.ctrlKey || event.metaKey) return;
      if (event.key !== "Escape") return;
      // A dialog opened above the page (the Files discard question inside the tools drawer, a
      // group sheet, ...) owns Escape; closing the drawer underneath it would discard the draft.
      if (
        localTools !== null &&
        document.querySelector('[role="dialog"]:not([data-lf-local-tools-drawer])') !== null
      ) {
        return;
      }
      const target = event.target as HTMLElement | null;
      if (target !== null && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT" || target.isContentEditable)) {
        return;
      }
      if (endDialogOpen) {
        if (!endBusy) {
          event.preventDefault();
          setEndDialogOpen(false);
        }
        return;
      }
      if (missionOpen) {
        event.preventDefault();
        setMissionOpen(false);
        return;
      }
      if (localTools !== null) {
        event.preventDefault();
        closeLocalTools();
        return;
      }
      if (panel !== null) {
        event.preventDefault();
        setPanel(null);
        return;
      }
      if (overlayOpen) {
        // In the live overlay Esc restores follow when the stage is fixed (never pauses), and
        // otherwise closes the overlay. The drawer/mission overlays were handled above.
        if (!selected.remote && !follow) {
          event.preventDefault();
          selectionPinnedTaskId.current = null;
          writeSelectedTaskPin(null);
          followSwitchedAt.current = null;
          setFollow(true);
          return;
        }
        event.preventDefault();
        setLocalTools(null);
        setOverlayOpen(false);
        return;
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [endDialogOpen, endBusy, missionOpen, localTools, panel, selected.remote, follow, overlayOpen, closeLocalTools]);

  // Navigation: two rail destinations (工作台 / 设置). The workbench keeps the task/window state;
  // settings holds AI 接入, 更新, 设备与群组 and 高级 (the old 本机/群组/接入与策略 pages are legacy).
  const goWorkbench = useCallback(() => {
    setMissionOpen(false);
    setEndDialogOpen(false);
    setOpsOpen(true);
    go({ kind: "home" }, "switch");
  }, [go]);

  const goSettings = useCallback(
    (tab: SettingsTab, mode: "switch" | "enter" = "switch") => {
      setMissionOpen(false);
      setEndDialogOpen(false);
      go({ kind: "settings", tab }, mode);
    },
    [go]
  );

  const onNavMachine = useCallback(() => goSettings("advanced"), [goSettings]);
  const onOpenGroup = useCallback(() => {
    if (hasGroup) goFleet("overview");
    else setPanel("group");
  }, [hasGroup, goFleet]);
  const onNavGroup = useCallback(() => {
    if (hasGroup) goFleet("overview");
    else setPanel("group");
  }, [hasGroup, goFleet]);

  const goAccess = useCallback(() => {
    goSettings("access");
  }, [goSettings]);

  const onOpenGroupPanel = useCallback(() => setPanel("group"), []);
  const onOpenMCP = goAccess;
  const onOpenTools = useCallback(() => goSettings("advanced"), [goSettings]);
  const onOpenSystem = useCallback(() => goSettings("devices"), [goSettings]);
  const onReloadTasks = useCallback(() => {
    if (selected.remote) {
      remote.retryTasks();
      return;
    }
    void loadTasks();
    void loadOperator();
    if (selectedTaskId !== null) {
      void loadTaskDetail(selectedTaskId);
      void loadApprovals(selectedTaskId);
    }
  }, [selected.remote, remote.retryTasks, loadTasks, loadOperator, selectedTaskId, loadTaskDetail, loadApprovals]);
  const onClearTestTasks = useCallback(async () => {
    if (clearTestBusy || selected.remote) return;
    setClearTestBusy(true);
    setClearTestError(null);
    setClearTestResult(null);
    const result = await clearTestTasks(fetchFn);
    if (!mountedRef.current) return;
    if (result.kind !== "ok") {
      setClearTestBusy(false);
      const detail = aiFailureDetail(result, locale);
      setClearTestError(tr(`清除发布测试任务失败：${detail}`, `Could not clear release test tasks: ${detail}`));
      return;
    }
    const ids = result.value.taskIds;
    const selectedCleared = selectedTaskIdRef.current !== null && ids.includes(selectedTaskIdRef.current);
    applyAi((state) => aiRemoveTasks(state, ids));
    setClearTestResult({ cleared: result.value.cleared, keptRunning: result.value.keptRunning, selectedCleared });
    if (selectedCleared) {
      // The selected record was removed: invalidate its in-flight detail/approval reads, clear
      // the pin and return to following so a remaining task (or the empty state) shows cleanly.
      taskDetailSeq.current += 1;
      approvalsSeq.current += 1;
      setSelectedTaskId(null);
      writeSelectedTaskId(null);
      selectionPinnedTaskId.current = null;
      writeSelectedTaskPin(null);
      setFollow(true);
      followSwitchedAt.current = null;
      setLockedWindow(null);
    }
    setClearTestBusy(false);
    void loadTasks();
  }, [clearTestBusy, selected.remote, fetchFn, tr, locale, applyAi, loadTasks]);
  const onRefresh = useCallback(() => {
    void refreshAfterChange();
    void loadGroup("retry");
  }, [refreshAfterChange, loadGroup]);

  // ── Interactive / embedded window content (only mounted in its window) ─────────────────────
  const interactiveTerminal = (
    <div
      className="lf-terminal-host"
      data-lf-tab-body="true"
      data-lf-tab="terminal"
      hidden={localTools?.tab !== "terminal" || undefined}
    >
      <div className="terminal-page lf-terminal-page">
        <section className="panel terminal-panel">
          <TerminalWorkspace
            key={grant.deviceId}
            grant={grant}
            visible={localTools?.tab === "terminal" && taskForPage?.state !== "handed_over"}
            deviceOnline={selected.online}
            lastSeenMs={null}
            deviceName={selected.name}
            liveLines={live.lines}
            liveRunning={live.running}
            liveState={live.state}
            liveLagged={live.lagged}
            tokenNames={new Map()}
            onGrantRefused={() => {}}
          />
        </section>
      </div>
    </div>
  );
  const interactiveBrowser = (
    <ScreenPage
      grant={grant}
      deviceId={selected.id}
      view="browser"
      onViewChange={(next) => setScreenView(next)}
      deviceOnline={selected.online}
    />
  );
  const embeddedFiles = (
    <FilesPage
      grant={grant}
      deviceOnline={selected.online}
      hidden={localTools?.tab !== "files"}
      onDirtyChange={setFilesDirty}
      leaveRequest={filesLeave}
    />
  );
  const embeddedRuns = (
    <RunsPage
      grant={grant}
      focusRunId={localTools?.tab === "runs" ? localTools.runId : null}
      hidden={localTools?.tab !== "runs"}
      onCountChange={setRunsCount}
      onOpenTerminal={
        taskForPage?.state === "handed_over" ? undefined : () => selectLocalTool("terminal")
      }
      onFocusConsumed={() => {
        setLocalTools((previous) =>
          previous !== null && previous.tab === "runs" && previous.runId !== null
            ? { ...previous, runId: null }
            : previous
        );
      }}
      deviceOnline={selected.online}
    />
  );
  const embeddedScreen = (
    <ScreenPage
      grant={grant}
      deviceId={selected.id}
      view={screenView}
      hidden={localTools?.tab !== "screen"}
      onViewChange={(next) => {
        setScreenView(next);
      }}
      deviceOnline={selected.online}
    />
  );

  const skipLink = (
    <a
      className="skip-link"
      href="#main"
      onClick={(event) => {
        event.preventDefault();
        const target = mainRef.current ?? document.getElementById("main");
        target?.focus();
      }}
    >
      {C.skipToContent}
    </a>
  );

  // Banner stack (group state facts keep their existing actions; only the chrome is D).
  const bannerActionLabel = (action: string): string =>
    action === "retry" ? C.bannerRetry : action === "sync" ? C.syncNow : action === "recovery" ? C.bannerRecovery : action === "accept" ? C.bannerAccept : action === "join" ? C.bannerJoin : action;
  const bannerNodes =
    syncError === null && view.banners.length === 0 ? null : (
      <div className="d-banners" data-lf-banners="true">
        {syncError !== null && (
          <div className="lf-error" role="alert" data-lf-sync-error="true">
            <span>{C.syncNotApplied}{syncError}</span>
            <button type="button" className="lf-btn lf-btn-small" disabled={syncing} onClick={() => void syncNow()}>
              {syncing ? C.syncingNow : C.retrySync}
            </button>
          </div>
        )}
        {view.banners.map((banner) => {
          const zh = dBannerText(banner.id, status, groupName, readReason);
          return (
          <div
            key={banner.id}
            className={banner.tone === "info" ? "lf-notice lf-banner" : "lf-error lf-banner"}
            role={banner.tone === "error" ? "alert" : "status"}
            data-lf-banner={banner.id}
            data-lf-banner-tone={banner.tone}
            data-lf-out-of-sync={banner.id === "out-of-sync" ? "true" : undefined}
            data-lf-admin-conflict={banner.id === "admin-conflict" ? "true" : undefined}
            data-lf-recovery-needed={banner.id === "recovery-needed" ? "true" : undefined}
            data-lf-pending-acceptance={banner.id === "pending-acceptance" ? "true" : undefined}
            data-lf-invite-reissue={banner.id === "invite-reissue" ? "true" : undefined}
            data-lf-removed={banner.id === "removed" ? "true" : undefined}
            data-lf-left={banner.id === "left" ? "true" : undefined}
            data-lf-legacy-pending={banner.id === "legacy-pending" ? "true" : undefined}
            data-lf-migration={banner.id === "migration" ? "true" : undefined}
          >
            <span>
              <strong>{zh !== null ? zh.title : banner.title}</strong> {zh !== null ? zh.body : banner.body}
            </span>
            {banner.action !== null && (
              <button
                type="button"
                className="lf-btn lf-btn-small"
                data-lf-banner-action={banner.action}
                disabled={bannerBusy(banner)}
                onClick={() => openBannerAction(banner)}
              >
                {bannerBusy(banner) ? "…" : bannerActionLabel(banner.action)}
              </button>
            )}
          </div>
          );
        })}
      </div>
    );

  const fleetProps: DFleetCommonProps = {
    status,
    view,
    thisId,
    thisName: facts.name,
    fleetRead,
    fetchFn,
    onRetryFleet: () => void loadFleet(),
    onOpenMachine: openMachine,
    onOpenAddMachine: () => openPanel("add"),
    onOpenProposals: () => openPanel("proposals"),
    onOpenRecovery: () => openPanel("recovery"),
    onOpenGroupPanel: () => openPanel("group"),
    onOpenActivity: () => goFleet("activity"),
    onOpenAccess: goAccess,
    onChanged: refreshAfterChange
  };

  // ── Onboarding (first run, not joined): one card, three choices, D ground ──────────────────
  if (onboarding) {
    return (
      <div className="app d-app d-onboarding-app" data-lf-shell="true" data-group-state="local" data-onboarding="true">
        {skipLink}
        <main className="lf-onboarding-main d-onboarding-main" id="main" tabIndex={-1} data-lf-main="true" ref={mainRef}>
          <DOnboarding
            onUseAlone={useAlone}
            onCreate={() => setPanel("create")}
            onJoin={() => setPanel("join")}
          />
        </main>
        {panel !== null && panel !== "mcp" && (
          <DGroupPanel
            view={panel}
            status={status}
            groupView={view}
            localEndpoint={localEndpoint}
            groupEndpoint={groupEndpoint}
            fetchFn={fetchFn}
            onClose={() => setPanel(null)}
            onRetryStatus={() => void loadGroup("retry")}
            onJoined={() => {
              setPanel(null);
              setPendingFleetNavigation(true);
            }}
            onLeft={leaveGroupView}
            onChanged={() => refreshAfterChange()}
            readFailed={readFailed}
            readReason={readReason}
          />
        )}
      </div>
    );
  }

  // Hostless phases fold into the shell's data-group-state values (`joined`, `local`,
  // `unreachable`, `checking`) — the state the D shell and tests read.
  const shellGroupState = checking
    ? "checking"
    : view.phase === "failed"
      ? "unreachable"
      : view.canReadFleet
        ? "joined"
        : "local";
  const groupChipLabel = checking
    ? C.checkingGroup
    : view.chipKind === "local"
      ? null
      : view.chipKind === "group"
        ? `Group: ${groupName ?? "group"}`
        : view.phase === "failed"
          ? groupName !== null
            ? C.groupOffline(groupName)
            : C.groupUnavailable
          : C.groupPending(groupName);

  // ── Settings tabs + the one-task workbench ────────────────────────────────────────────────
  const groupMemberCount = status?.members.length ?? null;
  const groupDesc =
    groupMemberCount !== null
      ? tr(
          `${groupMemberCount} 台电脑在同一个群组里。这里只读查看；要停止或恢复 AI，请在任务所在电脑上${trayStopOrResume(tr)}。`,
          `${groupMemberCount} computer${groupMemberCount === 1 ? " is" : "s are"} in this group. This page is read-only; to stop or resume the AI on the computer running the task, ${trayStopOrResume(tr)}.`
        )
      : tr(
          `群组页面只读；要停止或恢复 AI，请在任务所在电脑上${trayStopOrResume(tr)}。`,
          `Group pages are read-only; to stop or resume the AI on the computer running the task, ${trayStopOrResume(tr)}.`
        );
  const remoteNotice = selected.remote ? (
    <section className="dinv-card" data-lf-machine-remote-notice="true" aria-labelledby="ds-remote-title">
      <div className="dinv-card-head">
        <div>
          <h2 id="ds-remote-title">{tr("这是群组里的远端机器", "This is a remote group machine")}</h2>
          <p className="dinv-sub">
            {tr(
              `「${selected.name}」上的 AI 任务只能只读查看；要停止或恢复 AI，请在那台电脑上${trayStopOrResume(tr)}。本页没有暂停或结束入口。`,
              `AI tasks on “${selected.name}” are read-only here; to stop or resume the AI on that computer, ${trayStopOrResume(tr)}. This page has no pause or end control.`
            )}
          </p>
        </div>
        <button type="button" className="dh-btn" data-lf-remote-open-thread="true" onClick={() => go({ kind: "home" }, "enter")}>
          {tr("打开只读线程", "Open read-only thread")}
        </button>
      </div>
    </section>
  ) : null;
  const machinePageCommon = {
    device,
    deviceOnline: selected.online,
    grant,
    remote: effectiveMachine.remote,
    onBack: goWorkbench,
    onAccess: goAccess,
    fetchFn
  };
  const deviceFactsCard = (
    <section className="dinv-card" data-lf-device-info="true" aria-labelledby="ds-device-info-title">
      <div className="dinv-card-head">
        <div>
          <h2 id="ds-device-info-title">{tr("这台电脑", "This computer")}</h2>
          <p className="dinv-sub">
            {tr("电脑名、应用版本和所属群组。", "Name, app version and group.")}
          </p>
        </div>
      </div>
      <dl className="ds-facts" data-lf-device-facts="true">
        <div>
          <dt>{tr("电脑名", "Computer name")}</dt>
          <dd data-lf-device-name="true">{facts.name}</dd>
        </div>
        <div>
          <dt>{tr("应用版本", "App version")}</dt>
          <dd data-lf-device-version="true">{facts.version ?? snapshot?.version ?? tr("未知", "Unknown")}</dd>
        </div>
        <div>
          <dt>{tr("群组", "Group")}</dt>
          <dd data-lf-device-group="true">
            {hasGroup
              ? `${groupName ?? "group"} · ${groupMemberCount ?? status?.members.length ?? 0} ${tr("台电脑", "computers")}`
              : tr("未加入群组", "No group")}
          </dd>
        </div>
      </dl>
      <details className="ds-more" data-lf-device-details="true">
        <summary>{tr("技术信息（机器 ID、页面地址、数据目录）", "Technical details (machine ID, page URL, data directory)")}</summary>
        <dl className="ds-facts">
          <div>
            <dt>{tr("机器 ID", "Machine ID")}</dt>
            <dd>
              <code data-lf-device-id="true">{thisId}</code>
            </dd>
          </div>
          <div>
            <dt>{tr("页面地址", "Page URL")}</dt>
            <dd>
              <code>{window.location.origin}</code>
            </dd>
          </div>
          <div>
            <dt>{tr("数据目录", "Data directory")}</dt>
            <dd>
              <code data-lf-device-data-dir="true">{snapshot?.dataDir ?? tr("未知", "Unknown")}</code>
            </dd>
          </div>
        </dl>
      </details>
    </section>
  );
  const groupPageButtons: { key: FleetPage; label: string }[] = [
    { key: "overview", label: tr("总览", "Overview") },
    { key: "machines", label: tr("机器", "Machines") },
    { key: "activity", label: tr("活动", "Activity") }
  ];
  const groupCard = !hasGroup ? (
    <section className="dinv-card" data-lf-group-card="true" aria-labelledby="ds-group-title">
      <div className="dinv-card-head">
        <div>
          <h2 id="ds-group-title">{tr("群组", "Group")}</h2>
          <p className="dinv-sub">
            {tr(
              "这台电脑还没有加入群组。只用本机不需要群组；加入后可以把自己的几台电脑连在一起。",
              "This computer has not joined a group. A group is not needed to use it alone; joining connects a few of your own computers."
            )}
          </p>
        </div>
        <span className="dinv-tag">{tr("本机", "Local only")}</span>
      </div>
      <div className="dup-actions">
        <button type="button" className="dh-btn ink" data-lf-group-create="true" onClick={() => openPanel("create")}>
          {tr("创建群组", "Create a group")}
        </button>
        <button type="button" className="dh-btn" data-lf-group-join="true" onClick={() => openPanel("join")}>
          {tr("加入群组", "Join a group")}
        </button>
      </div>
      <p className="dinv-note">
        {tr(
          "加入群组需要管理员发来的邀请链接或邀请码。",
          "Joining a group needs an invite link or code from an admin."
        )}
      </p>
    </section>
  ) : (
    <section className="dinv-card" data-lf-group-card="true" aria-labelledby="ds-group-title">
      <div className="dinv-card-head">
        <div>
          <h2 id="ds-group-title">
            {tr("群组", "Group")} · {groupName ?? "group"}
          </h2>
          <p className="dinv-sub">{groupDesc}</p>
        </div>
        <div className="dup-actions">
          <button type="button" className="dh-btn" data-lf-page-group-manage="true" onClick={() => openPanel("group")}>
            {tr("群组管理", "Group management")}
          </button>
          <button type="button" className="dh-btn" data-lf-page-invite="true" onClick={() => openPanel("add")}>
            {tr("邀请机器", "Invite machine")}
          </button>
        </div>
      </div>
      <div className="ds-subtabs" role="tablist" aria-label={tr("群组页面", "Group pages")} data-lf-group-tabs="true">
        {groupPageButtons.map((item) => {
          const on = groupPage === item.key;
          return (
            <button
              key={item.key}
              type="button"
              role="tab"
              aria-selected={on}
              className={"ds-subtab" + (on ? " on" : "")}
              data-lf-group-subtab={item.key}
              onClick={() => setGroupPage(item.key)}
            >
              {item.label}
              {item.key === "machines" && groupMemberCount !== null && <span className="n">{groupMemberCount}</span>}
            </button>
          );
        })}
      </div>
      <div
        className="d-group-page"
        data-lf-fleet="true"
        data-lf-fleet-page={groupPage}
        data-lf-fleet-overview={groupPage === "overview" ? "true" : undefined}
        data-lf-fleet-machines={groupPage === "machines" ? "true" : undefined}
        data-lf-fleet-activity={groupPage === "activity" ? "true" : undefined}
      >
        {status === null ? (
          <p className="d-muted" role="status">{C.readingGroup}</p>
        ) : groupPage === "overview" ? (
          <DGroupOverview {...fleetProps} onOpenMachines={() => setGroupPage("machines")} />
        ) : groupPage === "machines" ? (
          <DGroupMachines {...fleetProps} onOpenMachines={() => setGroupPage("machines")} />
        ) : (
          <DGroupActivity {...fleetProps} onOpenMachines={() => setGroupPage("machines")} />
        )}
      </div>
    </section>
  );
  const accessTab = (
    <DInviteAccess
      fetchFn={fetchFn}
      joined={routeJoined}
      groupName={groupName}
      groupEndpoint={groupEndpoint}
      localEndpoint={localEndpoint}
      tokenFile={snapshot?.tokenFile ?? null}
      tokenCommand={snapshot?.tokenCommand ?? null}
      thisId={thisId}
      thisName={facts.name}
      isAdmin={view.isAdmin}
      onChanged={refreshAfterChange}
    />
  );
  const updateTab = (
    <DUpdateRollback
      fetchFn={fetchFn}
      restartFn={selected.remote ? undefined : () => callTool(grant, "host.restart", {})}
    />
  );
  const devicesTab = (
    <div className="d-stack" data-lf-devices="true">
      {remoteNotice}
      {deviceFactsCard}
      {groupCard}
    </div>
  );
  const advancedTab = selected.remote ? (
    <div className="d-stack" data-lf-advanced="true">
      {remoteNotice}
      {deviceFactsCard}
    </div>
  ) : (
    <div className="d-stack d-advanced" data-lf-advanced="true">
      <p className="dinv-note" data-lf-advanced-note="true">
        {tr(
          "工具目录、插件、长期记忆、后台进程、最近操作与日志都在这里；连接与令牌在「AI 接入」管理。这些不再是首页的一部分。",
          "Tool catalogue, plugins, long-term memory, background processes, recent operations and logs live here; connections and tokens are managed under AI access. They are no longer part of the home page."
        )}
      </p>
      <DMachineToolsPage {...machinePageCommon} />
      <DMachineSystemPage
        {...machinePageCommon}
        version={effectiveMachine.version}
        snapshotVersion={snapshot?.version ?? null}
        joined={hasGroup}
        groupName={groupName}
        onGroup={hasGroup ? () => goFleet("overview") : undefined}
      />
      <section className="dinv-card" data-lf-legacy-workbench-card="true">
        <div className="dinv-card-head">
          <div>
            <h2>{tr("旧版桌面视图（调试）", "Legacy desktop view (debug)")}</h2>
            <p className="dinv-sub">
              {tr(
                "旧版多窗口观察视图，仅供排查问题；日常请用工作台的只读记录和「本机工具」。",
                "The old multi-window observation view, kept for troubleshooting only; use the workbench record and Local tools for daily work."
              )}
            </p>
          </div>
          <button
            type="button"
            className="dh-btn"
            data-lf-open-legacy-workbench="true"
            onClick={() => setOverlayOpen(true)}
          >
            {tr("打开旧版视图", "Open legacy view")}
          </button>
        </div>
      </section>
    </div>
  );
  const settingsTab: SettingsTab = route.kind === "settings" ? route.tab : "access";
  const settingsNode = (
    <DSettings
      tab={settingsTab}
      onTab={(tab) => goSettings(tab)}
      access={accessTab}
      update={updateTab}
      devices={devicesTab}
      advanced={advancedTab}
    />
  );
  // The selected task's activity-record read: remote summaries are already observed ("ok");
  // a local task is "loading" until its document read answers, then "ok" or "failed".
  const pageDetail: { state: "loading" | "ok" | "failed"; detail: string | null } =
    selected.remote || taskForPage === null
      ? { state: "ok", detail: null }
      : detailRead !== null && detailRead.taskId === taskForPage.id
        ? { state: detailRead.state, detail: detailRead.detail }
        : { state: "loading", detail: null };
  const retryPageTasks = selected.remote ? remote.retryTasks : () => void loadTasks();
  const homeNode = (
    <DHome
      machineName={effectiveMachine.name}
      tasks={desktopTasks}
      selectedTask={taskForPage}
      selectedView={taskView}
      onSelectTask={(id) => selectTask(id)}
      observation={pageObservation}
      feedLive={feedLive}
      feedConnecting={feedConnecting}
      feedEverLive={feedEverLive}
      operatorPaused={ai.operatorPaused}
      remote={selected.remote}
      nowMs={nowMs}
      onOpenAccess={goAccess}
      onOpenTools={() => openLocalTool("terminal")}
      onClearTestTasks={() => void onClearTestTasks()}
      clearTestBusy={clearTestBusy}
      clearTestError={clearTestError}
      clearTestResult={clearTestResult}
      tasksState={desktopTasksState}
      tasksReadDetail={selected.remote ? remote.tasksError : tasksRead.detail}
      onRetryTasks={retryPageTasks}
      detailState={pageDetail.state}
      detailError={pageDetail.detail}
      onRetryDetail={() => {
        if (taskForPage !== null && !selected.remote) void loadTaskDetail(taskForPage.id);
      }}
      connectedClients={connectedClients}
      relatedRecords={workbenchRecords.records}
      relatedState={workbenchRecords.state}
      relatedError={workbenchRecords.error}
      onRetryRelated={workbenchRecords.retry}
      recordCounts={workbenchRecords.counts}
      onOpenRecord={(id) => go({ kind: "records", id })}
    />
  );
  const homeStat = homeStatus({
    tasks: desktopTasks,
    selected: taskForPage,
    operatorPaused: ai.operatorPaused,
    feedLive,
    feedEverLive,
    tasksState: desktopTasksState,
    remote: selected.remote,
    connectedClients,
    locale
  });
  const wbProps: DWorkbenchProps = {
    machineName: contextMachine.name,
    machineOptions: machineOptions.map((option) => ({
      key: option.key,
      name: option.name,
      online: option.online,
      remote: option.remote
    })),
    machineKey: effectiveMachine.key,
    onSelectMachine: selectMachine,
    groupState: shellGroupState,
    groupChipLabel,
    groupChipWarn: view.chipTone === "warn",
    hasGroup,
    onOpenGroup,
    onOpenGroupPanel,
    onOpenMCP,
    onOpenTools,
    onOpenSystem,
    onOpenFleet: (page) => goFleet(page),
    onRefresh,
    onReloadTasks,
    task: taskForPage,
    view: taskView,
    pendingApprovals,
    history: pageHistory,
    recentTasks: pageRecentTasks,
    onSelectTask: selectTask,
    nowMs,
    liveStatus,
    operatorPaused: ai.operatorPaused,
    feedLive,
    tasksState: desktopTasksState,
    remote: selected.remote,
    observation: pageObservation,
    observeLiveSinceMs,
    onObserveRetry: pageObserveRetry,
    decidingApprovalId,
    decisionError,
    onDecide: (approval, decision) => void onDecide(approval, decision),
    onRetryDecision: (approval, decision) => void onDecide(approval, decision),
    pauseBusy,
    pauseError,
    pausedForTask,
    onTogglePause: toggleOperatorPause,
    takeover: { busy: takeoverBusy, error: takeoverError, inflight: inflightCalls },
    onTakeover,
    onCancelInflightTakeover: () => void onCancelInflightTakeover(),
    onWaitRetryTakeover,
    handbackBusy,
    handbackError,
    onHandback: () => void onHandback(),
    endDialogOpen,
    onOpenEnd: () => setEndDialogOpen(true),
    onCloseEnd: () => {
      if (!endBusy) setEndDialogOpen(false);
    },
    onConfirmEnd: (outcome, reason) => void confirmEnd(outcome, reason),
    endBusy,
    endError,
    onCancelCall: (trace) => void onCancelCall(trace),
    cancellingTrace,
    cancelError,
    focusedWindow,
    windowTabs,
    follow,
    onFocusWindow: focusWindow,
    onToggleFollow,
    missionOpen,
    onOpenMission: () => setMissionOpen(true),
    onCloseMission: () => setMissionOpen(false),
    interactiveTerminal: selected.remote ? null : interactiveTerminal,
    interactiveBrowser: selected.remote ? null : interactiveBrowser,
    embeddedFiles: selected.remote ? null : embeddedFiles,
    embeddedRuns: selected.remote ? null : embeddedRuns,
    embeddedScreen: selected.remote ? null : embeddedScreen,
    onOpenLocalTool: openLocalTool,
    onOpenTaskRun: openTaskRun,
    openWindowRequest: windowOpenRequest,
    loadRunRecord: selected.remote ? null : loadRunRecord,
    opsOpen,
    onToggleOps: () => setOpsOpen((open) => !open),
    onRailHome: goWorkbench,
    onNavWorkbench: goWorkbench,
    onNavMachine,
    onNavGroup,
    onNavAccess: goAccess
  };
  // The desktop AI workbench receives the whole task list, bounded live tails and the global
  // status; its stage switches windows in place (view only) instead of navigating to 本机 tools.
  const desktopProps: DDesktopProps = {
    ...wbProps,
    allTasks: desktopTasks,
    tails,
    desktopStatus,
    focusedWindow: desktopFocusedWindow,
    onFocusWindow: (window) => setDesktopWindow(window),
    onOpenTaskRun: () => setDesktopWindow("runs")
  };

  const liveOverlay = overlayOpen ? (
    <div
      className="dh-overlay"
      data-lf-overlay="true"
      role="dialog"
      aria-modal="true"
      aria-label={tr("旧版桌面视图", "Legacy desktop view")}
    >
      <header className="dh-overlay-head">
        <div>
          <p className="dh-eyebrow">{tr("旧版桌面视图（调试）", "Legacy desktop view (debug)")}</p>
          <span className="dh-overlay-note">
            {tr(
              `旧版多窗口只读观察视图；没有暂停、审批、接手或结束控件。停止或恢复 AI：${trayStopOrResume(tr)}。`,
              `The old multi-window read-only observation view; no pause, approval, takeover or end controls. To stop or resume the AI: ${trayStopOrResume(tr)}.`
            )}
          </span>
        </div>
        <button
          type="button"
          className="dh-btn"
          data-lf-overlay-close="true"
          onClick={() => {
            setLocalTools(null);
            setOverlayOpen(false);
          }}
        >
          {tr("关闭旧版视图", "Close legacy view")}
        </button>
      </header>
      <div className="body dx-body dh-live-body" data-lf-body="true" data-lf-desktop="true">
        <DDesktopOps {...desktopProps} />
        <DDesktopStage {...desktopProps} />
      </div>
    </div>
  ) : null;


  const localToolsDrawer = localTools !== null ? (
    <DLocalToolsDrawer
      handedOver={taskForPage?.state === "handed_over"}
      activeTab={localTools.tab}
      onSelectTab={selectLocalTool}
      onClose={closeLocalTools}
      runsCount={runsCount}
    >
      {terminalSeen && taskForPage?.state !== "handed_over" && interactiveTerminal}
      {filesSeen && embeddedFiles}
      {runsSeen && embeddedRuns}
      {screenSeen && embeddedScreen}
    </DLocalToolsDrawer>
  ) : null;

  const goSettingsFromRail = () => goSettings(route.kind === "settings" ? route.tab : "access");
  const goRecordsFromRail = () => go({ kind: "records", id: null });
  // Records belong to this machine only. With a remote machine selected the page explains that
  // and calls nothing, so the local grant is always this machine's and remote is an explicit flag.
  const recordsNode = (
    <DRecords
      grant={selected.remote ? null : { deviceId: thisId, envelope: null }}
      remote={selected.remote}
      recordId={route.kind === "records" ? (route.id ?? undefined) : undefined}
      onSelectRecord={(id) => go(id === null ? { kind: "records", id: null } : { kind: "records", id })}
      onRunningLoopsChange={setRecordsLoopRunning}
    />
  );
  return (
    <div
      className="app d-app dh-app"
      data-lf-shell="true"
      data-group-state={shellGroupState}
      data-lf-group-phase={checking ? "checking" : view.phase}
      data-lf-out-of-sync={view.outOfSync ? "true" : undefined}
      data-onboarding="false"
      data-lf-status-refresh-ms={refreshMs}
      data-lf-overlay-open={overlayOpen ? "true" : undefined}
    >
      {skipLink}
      <DShell
        active={route.kind === "records" ? "records" : route.kind === "settings" ? "settings" : "home"}
        machineOptions={machineOptions.map((option) => ({
          key: option.key,
          name: option.name,
          online: option.online,
          remote: option.remote
        }))}
        machineKey={effectiveMachine.key}
        onSelectMachine={selectMachine}
        status={homeStat}
        groupState={shellGroupState}
        onHome={goWorkbench}
        onRecords={goRecordsFromRail}
        onSettings={goSettingsFromRail}
        loopRunning={recordsLoopRunning}
      >
        {route.kind === "settings" ? settingsNode : route.kind === "records" ? recordsNode : homeNode}
      </DShell>
      {liveOverlay}
      {localToolsDrawer}
      {bannerNodes}

      {refreshing && (
        <p className="sr-only" role="status">{C.checkingGroup}</p>
      )}

      {panel !== null && panel !== "mcp" && (
        <DGroupPanel
          view={panel}
          status={status}
          groupView={view}
          localEndpoint={localEndpoint}
          groupEndpoint={groupEndpoint}
          fetchFn={fetchFn}
          onClose={() => setPanel(null)}
          onRetryStatus={() => void loadGroup("retry")}
          onJoined={() => {
            setPanel(null);
            setPendingFleetNavigation(true);
          }}
          onLeft={leaveGroupView}
          onChanged={() => refreshAfterChange()}
          readFailed={readFailed}
          readReason={readReason}
        />
      )}
    </div>
  );
}

/** Test seam: clear the local page's transport scope (localDoor/deviceLocal) between cases. */
export function resetLocalPageForTest(): void {
  leaveLocalDoor();
  noteLocalScope("hub");
}
