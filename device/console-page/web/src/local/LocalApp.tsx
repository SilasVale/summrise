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
  resolveHash,
  routeHash,
  writeOnboarded,
  writeRememberedRoute,
  writeSelectedTaskId,
  DEFAULT_LOCAL_HASH,
  FLEET_PAGE_LABELS,
  LOCAL_TABS,
  LOCAL_TAB_LABELS,
  machineKey,
  readCachedHostlessStatus,
  readOnboarded,
  writeCachedHostlessStatus
} from "../localRoutes";
import type { LocalRoute, LocalTab } from "../localRoutes";
import logoUrl from "../logo.svg";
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
import { SystemPage } from "../SystemPage";
import { TerminalWorkspace } from "../TerminalWorkspace";
import { ToolsTab } from "../ToolsTab";
import type { Grant } from "../terminal";
import {
  FleetPage,
  LocalAccess,
  LocalActivity,
  LocalMachines,
  LocalOverview,
  roleLabel
} from "./LocalFleet";
import { LocalGroupPanel, LocalOnboarding, type PanelView } from "./LocalGroup";
import { AiOpsSidebar } from "./AiOpsSidebar";
import { WindowStage } from "./WindowStage";
import { PauseIcon, PlayIcon } from "./aiIcons";
import { AI_COPY, aiErrorSentence } from "./localAiCopy";
import {
  aiDefaultWindow,
  aiElapsedClock,
  aiElapsedMs,
  aiFollowTarget,
  aiLiveStatus,
  aiMergeApprovals,
  aiMergeOperator,
  aiMergeTaskList,
  aiMergeTaskRead,
  aiMergeTaskReadUnderEvents,
  aiPendingApprovals,
  aiTaskView,
  aiTasksNewestFirst,
  aiTaskWindows,
  aiWindowForTab,
  aiWindowTab,
  type AiWindowKind
} from "./localAiModel";
import { useLocalFeed } from "./localFeed";
import "./local.css";
import "./ai.css";

const defaultFetch: FetchLike = (input, init) => fetch(input, init);

/**
 * How often the page re-checks membership while joined. A peer going quiet while the page stays
 * open must flip the page to the out-of-sync state without waiting for a manual Retry, and the same
 * read runs on window focus / visibility change. Tests inject a short interval through the
 * `statusRefreshMs` prop (or drive the focus event directly).
 */
export const GROUP_STATUS_REFRESH_MS = 20_000;

const RAIL_ICONS: Record<LocalTab | "overview" | "machines" | "activity" | "access", string> = {
  terminal: "M4 5h16v14H4zM7.5 9l3 3-3 3M12.5 15h4",
  screen: "M3 4.5h18v11H3zM8 19.5h8M12 15.5v4",
  files: "M3 6.5h6.5l2 2H21v10H3z",
  runs: "M4 6h16M4 12h16M4 18h10",
  tools: "M14.5 6.5a3.5 3.5 0 0 0-4.7 4.4L4 16.7 7.3 20l5.8-5.8a3.5 3.5 0 0 0 4.4-4.7l-2.2 2.2-2.3-2.3 2.2-2.2z",
  machine: "M4 5h16v10H4zM8 19h8M12 15v4",
  overview: "M4 10.5 12 4l8 6.5V20H4v-9.5ZM9.5 20v-5.5h5V20",
  machines: "M3 4.5h13v10H3zM7 19h5M9.5 14.5V19M19 8h2v12h-6v-2",
  activity: "M3 12h4l2.5-6 4 12 2.5-6h5",
  access: "M9 10V7a3 3 0 0 1 6 0v3M6 10h12v10H6zM12 14v2"
};

const FLEET_ORDER = ["overview", "machines", "activity", "access"] as const;

type MachineOption = {
  key: string;
  id: string;
  name: string;
  online: boolean;
  version: string | null;
  role: string;
  remote: boolean;
};

function RailIcon({ path }: { path: string }) {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d={path} />
    </svg>
  );
}

function initialHash(): string {
  const direct = typeof window === "undefined" ? "" : window.location.hash;
  if (resolveHash(direct, { joined: true }).canonical !== null) return direct === "" ? DEFAULT_LOCAL_HASH : direct;
  const remembered = readRememberedRoute();
  if (remembered !== null && resolveHash(remembered, { joined: true }).canonical !== null) return remembered;
  return DEFAULT_LOCAL_HASH;
}

function surfacePlainSentence(groupName: string | null, remote: boolean, readFailed: boolean): string {
  if (groupName === null) {
    if (readFailed) {
      return "This machine's group state could not be read right now. Local tabs keep working; Retry from the banner.";
    }
    return remote
      ? "A group machine; its group facts are not known right now, so its tabs may fail until the group state is read."
      : "Works directly on this machine with no group and no sign-in. Full six tabs are local.";
  }
  if (readFailed) {
    return `This machine belongs to group "${groupName}", but its group state could not be read right now. Local tabs keep working; cached facts stay in the group panel.`;
  }
  if (remote) {
    return `A machine in group "${groupName}", reached directly from this machine over the group's mesh session. Local tabs stay available.`;
  }
  return `Same page, same origin: machine tabs always work; Fleet appears because this machine belongs to group "${groupName}".`;
}

/** The chip/pill dot class for a hostless tone. */
function dotClass(tone: "ok" | "warn" | "neutral"): string {
  return tone === "ok" ? "lf-dot lf-dot-ok" : tone === "warn" ? "lf-dot lf-dot-warn" : "lf-dot lf-dot-neutral";
}

const BANNER_ACTION_LABEL: Record<string, string> = {
  retry: "Retry",
  sync: "Sync now",
  recovery: "Open recovery",
  accept: "Review",
  join: "Join a group",
  create: "Create a group"
};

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
  const [onboarded, setOnboarded] = useState<boolean>(() => readOnboarded());
  const [panel, setPanel] = useState<PanelView | null>(null);
  const [hash, setHash] = useState<string>(() => initialHash());
  const [selectedKey, setSelectedKey] = useState<string>("this");
  const [screenView, setScreenView] = useState<"desktop" | "browser">("desktop");
  const [openTool, setOpenTool] = useState<string | null>(null);
  const [fleetRead, setFleetRead] = useState<HostlessRead<HostlessFleet> | null>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const [pendingFleetNavigation, setPendingFleetNavigation] = useState(false);
  const statusFlight = useRef<Promise<GroupStatusModelRead> | null>(null);
  const mountedRef = useRef(true);
  const fleetSeq = useRef(0);
  const menuSummaryRef = useRef<HTMLElement | null>(null);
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
  const route: LocalRoute = derived.route ?? { kind: "machine", machine: "this", tab: "terminal" };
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
    go({ kind: "fleet", page: "overview" }, "enter");
  }, [pendingFleetNavigation, routeJoined, go]);

  // ── Machines: this machine plus the group's machines when joined ────────────────────────────
  const machineOptions = useMemo<MachineOption[]>(() => {
    const options: MachineOption[] = [
      {
        key: "this",
        id: thisId,
        name: facts.name,
        online: !readFailed,
        version: facts.version ?? snapshot?.version ?? null,
        role: view.role !== "" ? roleLabel(view.role) : "",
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

  const effectiveMachine = useMemo<MachineOption>(() => {
    const wanted = route.kind === "machine" ? route.machine : "this";
    return (
      machineOptions.find((option) => option.key === wanted || option.id === wanted) ?? machineOptions[0]!
    );
  }, [machineOptions, route]);

  // The selected machine follows the route on a machine page and survives a Fleet visit.
  useEffect(() => {
    if (route.kind === "machine") setSelectedKey(effectiveMachine.key);
  }, [route, effectiveMachine.key]);

  const contextMachine = useMemo<MachineOption>(() => {
    if (route.kind === "machine") return effectiveMachine;
    return machineOptions.find((option) => option.key === selectedKey) ?? machineOptions[0]!;
  }, [route, effectiveMachine, machineOptions, selectedKey]);

  // Settle the address on its canonical spelling once the first membership answer is known: a
  // `#fleet/...` bookmark on a not-joined/removed machine lands on this machine's Terminal, and a
  // stale remote key falls back to this machine.
  useEffect(() => {
    if (!checked) return;
    const raw = window.location.hash;
    // An unknown fragment is an in-page anchor, not a route: keep the view and leave the address
    // alone. A known route (or an empty address: first run / remembered route) is settled.
    if (raw !== "" && !derived.known) return;
    const wanted =
      route.kind === "machine"
        ? routeHash({ kind: "machine", machine: effectiveMachine.key, tab: route.tab })
        : canonical;
    if (wanted !== hash) setHash(wanted);
    if (wanted !== raw) navigate("form", wanted);
  }, [checked, canonical, derived.known, hash, route, effectiveMachine.key]);

  const activeMachineKey = effectiveMachine.key;
  const selected = effectiveMachine;
  const grant: Grant = useMemo(() => ({ deviceId: selected.id, envelope: null }), [selected.id]);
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
  const [tasksRead, setTasksRead] = useState<{ state: "connecting" | "ok" | "failed" }>({ state: "connecting" });
  const [decidingApprovalId, setDecidingApprovalId] = useState<string | null>(null);
  const [decisionError, setDecisionError] = useState<string | null>(null);
  const [pauseBusy, setPauseBusy] = useState(false);
  const [pauseError, setPauseError] = useState<string | null>(null);
  const [opsOpen, setOpsOpen] = useState(true);
  const [follow, setFollow] = useState(true);
  const [lockedWindow, setLockedWindow] = useState<AiWindowKind | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const tasksSeq = useRef(0);
  const taskDetailSeq = useRef(0);
  const approvalsSeq = useRef(0);
  const taskFallbackApplied = useRef(false);
  const lastRecoveries = useRef(live.recoveries);

  const loadTasks = useCallback(async () => {
    const seq = ++tasksSeq.current;
    const startVersion = versionRef.current;
    const result = await listTasks(fetchFn);
    if (seq !== tasksSeq.current || !mountedRef.current) return;
    if (result.kind !== "ok") {
      setTasksRead((current) => (current.state === "ok" ? current : { state: "failed" }));
      return;
    }
    setTasksRead({ state: "ok" });
    const fresh = versionRef.current === startVersion;
    const tasks = result.value;
    applyAi((state) => {
      if (fresh) return aiMergeTaskList(state, tasks);
      // Events landed while the list was in flight: add only tasks the stream has not seen yet.
      let next = state;
      for (const task of tasks) {
        if (next.tasks[task.id] === undefined) next = aiMergeTaskList(next, [task]);
      }
      return next;
    });
  }, [fetchFn, applyAi]);

  const loadOperator = useCallback(async () => {
    const startVersion = versionRef.current;
    const result = await operatorSnapshot(fetchFn);
    if (!mountedRef.current || result.kind !== "ok") return;
    // An event landed since the snapshot was requested: it is newer than this read; skip it.
    if (versionRef.current !== startVersion) return;
    applyAi((state) => aiMergeOperator(state, result.value));
  }, [fetchFn, applyAi]);

  const loadTaskDetail = useCallback(
    async (taskId: string) => {
      const seq = ++taskDetailSeq.current;
      const startVersion = versionRef.current;
      const result = await getTask(taskId, fetchFn);
      if (seq !== taskDetailSeq.current || !mountedRef.current || result.kind !== "ok") return;
      const fresh = versionRef.current === startVersion;
      applyAi((state) => (fresh ? aiMergeTaskRead(state, result.value.task) : aiMergeTaskReadUnderEvents(state, result.value.task)));
    },
    [fetchFn, applyAi]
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

  // A reconnect snapshot is the cue to reread bounded state; nothing here runs on a timer.
  useEffect(() => {
    if (live.recoveries <= lastRecoveries.current) return;
    lastRecoveries.current = live.recoveries;
    void loadTasks();
    void loadOperator();
    if (selectedTaskId !== null) {
      void loadTaskDetail(selectedTaskId);
      void loadApprovals(selectedTaskId);
    }
  }, [live.recoveries, loadTasks, loadOperator, loadTaskDetail, loadApprovals, selectedTaskId]);

  // Explicit task selection is boot for that task's document and pending approvals (one read each).
  useEffect(() => {
    setDecisionError(null);
    setPauseError(null);
    if (selectedTaskId === null) return;
    void loadTaskDetail(selectedTaskId);
    void loadApprovals(selectedTaskId);
  }, [selectedTaskId, loadTaskDetail, loadApprovals]);

  // The first successful task read picks the selected task: the stored id when it is still
  // current, else the newest running/handed-over task, else none. Later events do not steal it.
  useEffect(() => {
    if (tasksRead.state !== "ok" || taskFallbackApplied.current) return;
    taskFallbackApplied.current = true;
    const stored = readSelectedTaskId();
    if (stored !== null && ai.tasks[stored] !== undefined) {
      setSelectedTaskId(stored);
      writeSelectedTaskId(stored);
      return;
    }
    const fallback = aiTasksNewestFirst(ai).find((task) => task.state === "running" || task.state === "handed_over") ?? null;
    setSelectedTaskId(fallback?.id ?? null);
    writeSelectedTaskId(fallback?.id ?? null);
  }, [tasksRead, ai]);

  const selectedTask = selectedTaskId !== null ? ai.tasks[selectedTaskId] ?? null : null;
  const pendingApprovals = useMemo(() => aiPendingApprovals(ai, selectedTaskId), [ai, selectedTaskId]);

  const selectTask = useCallback((taskId: string | null) => {
    setSelectedTaskId(taskId);
    writeSelectedTaskId(taskId);
    setFollow(true);
    setLockedWindow(null);
  }, []);

  const onDecide = useCallback(
    async (approvalId: string, decision: "allow_once" | "deny") => {
      if (decidingApprovalId !== null) return;
      setDecidingApprovalId(approvalId);
      setDecisionError(null);
      const result = await decideApproval(approvalId, decision, fetchFn);
      if (!mountedRef.current) return;
      setDecidingApprovalId(null);
      if (result.kind !== "ok") {
        const uncertain = result.code === "timeout" || result.code === "network";
        setDecisionError(uncertain ? AI_COPY.unknownResult : aiErrorSentence(result.code));
        // Reconcile with one bounded read; the same decision is never sent twice.
        void loadApprovals(selectedTaskId);
      }
    },
    [decidingApprovalId, fetchFn, loadApprovals, selectedTaskId]
  );
  // The tab title follows the local route table; the hub page's title effect stays out of local.
  const pageTitle = route.kind === "fleet" ? FLEET_PAGE_LABELS[route.page] : LOCAL_TAB_LABELS[route.tab];
  useEffect(() => {
    document.title = onboarding ? "Set up · Summrise" : `${pageTitle} · Summrise`;
  }, [onboarding, pageTitle]);

  const localEndpoint = status?.mcp.local ?? snapshot?.mcpEndpoint ?? `${window.location.origin}/mcp`;
  const groupEndpoint = status?.mcp.group ?? `${window.location.origin}/mcp/all`;

  const openPanel = (view: PanelView) => {
    setMenuOpen(false);
    setPanel(view);
  };
  // Rail tab click. With a running task selected the click locks follow to that destination's
  // window (Tools/Machine are full destinations and simply leave window mode); it is an operator
  // action, so the route is remembered. Auto-follow below never writes the remembered route.
  const goTab = (tab: LocalTab) => {
    setOpenTool(null);
    if (taskForPage !== null) {
      if (tab === "tools" || tab === "machine") {
        setFollow(false);
      } else {
        const window = aiWindowForTab(tab, screenView);
        setFollow(false);
        setLockedWindow(window);
        if (window === "browser") setScreenView("browser");
        else if (window === "screen") setScreenView("desktop");
      }
    }
    go({ kind: "machine", machine: activeMachineKey, tab }, "switch");
  };
  const goFleet = (page: "overview" | "machines" | "activity" | "access", mode: "switch" | "enter" = "switch") => {
    if (!routeJoined) return;
    go({ kind: "fleet", page }, mode);
  };
  const selectMachine = (key: string) => {
    setSelectedKey(key);
    const tab = route.kind === "machine" ? route.tab : "terminal";
    go({ kind: "machine", machine: key, tab }, "enter");
  };
  const openMachine = (id: string) => {
    go({ kind: "machine", machine: id === thisId ? "this" : machineKey(id), tab: "terminal" }, "enter");
  };
  const useAlone = () => {
    writeOnboarded(true);
    setOnboarded(true);
    // Choosing "Use this machine only" is an operator navigation: it also writes the remembered
    // machine route (the canonical settle effect no longer rewrites the memory; auto-follow must
    // never do so).
    if (route.kind !== "machine") {
      go({ kind: "machine", machine: "this", tab: "terminal" }, "enter");
      return;
    }
    writeRememberedRoute(routeHash(route));
  };
  const leaveGroupView = () => {
    setPanel(null);
    void refreshAfterChange();
    go({ kind: "machine", machine: "this", tab: "terminal" }, "enter");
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
        openPanel(
          view.recoveryPendingAcceptance && view.pendingAcceptance.length === 0 ? "recovery" : "proposals"
        );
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

  // ── Window mode, follow/lock and operator pause (design/page.md §3.2, §3.5, D10) ────────────
  const taskForPage = selected.remote ? null : selectedTask;
  const taskView = useMemo(
    () => (taskForPage !== null ? aiTaskView(taskForPage, { nowMs, approvals: pendingApprovals }) : null),
    [taskForPage, nowMs, pendingApprovals]
  );
  const liveStatus = aiLiveStatus(taskForPage, ai.operatorPaused, selected.remote);
  const pausedForTask = taskForPage !== null && (taskForPage.paused || ai.operatorPaused);
  // Task window mode covers the four window destinations; Tools and Machine always render their
  // full destination page without a window strip (design/page.md §1.2).
  const taskStage = taskForPage !== null && route.kind === "machine" && route.tab !== "tools" && route.tab !== "machine";
  const taskWindows = useMemo(() => aiTaskWindows(taskForPage), [taskForPage]);
  const followTarget = useMemo(
    () => (taskForPage !== null ? aiFollowTarget(taskForPage, taskForPage.calls, follow ? null : lockedWindow) : null),
    [taskForPage, follow, lockedWindow]
  );
  const defaultWindow = taskForPage !== null ? aiDefaultWindow(taskForPage) : "browser";
  const focusedWindow: AiWindowKind = follow ? followTarget?.window ?? defaultWindow : lockedWindow ?? defaultWindow;
  const effectiveRailTab: LocalTab = taskStage ? aiWindowTab(focusedWindow) : route.kind === "machine" ? route.tab : "terminal";
  const activeTab: LocalTab = taskStage ? aiWindowTab(focusedWindow) : route.kind === "machine" ? route.tab : "terminal";
  const activeScreenView: "desktop" | "browser" = taskStage ? (focusedWindow === "browser" ? "browser" : "desktop") : screenView;
  const activeDockWindow: AiWindowKind | null =
    route.kind === "machine"
      ? route.tab === "screen"
        ? screenView === "browser"
          ? "browser"
          : null
        : route.tab === "terminal" || route.tab === "files" || route.tab === "runs"
          ? route.tab
          : null
      : null;

  // A local UI clock for elapsed times and countdowns only; it issues no read and no request.
  useEffect(() => {
    if (taskForPage === null || taskForPage.state !== "running") return;
    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [taskForPage]);

  // Auto-follow moves the address to the focused window's mapped tab with a replace and never
  // writes the remembered route; operator clicks go through goTab/focusWindow instead.
  useEffect(() => {
    if (!taskStage || route.kind !== "machine") return;
    const wantedTab = aiWindowTab(focusedWindow);
    if (route.tab === wantedTab) return;
    const wantedHash = routeHash({ kind: "machine", machine: activeMachineKey, tab: wantedTab });
    setHash(wantedHash);
    navigate("form", wantedHash);
  }, [taskStage, route, focusedWindow, activeMachineKey]);

  // Lock a window and move the address to its mapped destination (operator choice; follow off).
  const focusWindow = useCallback(
    (window: AiWindowKind) => {
      setFollow(false);
      setLockedWindow(window);
      if (window === "browser") setScreenView("browser");
      else if (window === "screen") setScreenView("desktop");
      if (route.kind !== "machine") return;
      const tab = aiWindowTab(window);
      if (route.tab !== tab) {
        const nextHash = routeHash({ kind: "machine", machine: activeMachineKey, tab });
        setHash(nextHash);
        navigate("form", nextHash);
      }
    },
    [route, activeMachineKey]
  );
  const onDockWindow = (window: AiWindowKind) => {
    if (taskStage) {
      focusWindow(window);
      return;
    }
    if (window === "browser" || window === "screen") setScreenView("browser");
    go({ kind: "machine", machine: activeMachineKey, tab: aiWindowTab(window) }, "switch");
  };
  // Pause follows operator.md §3: task pause is per-task (`scope:"task"`), topbar pause is
  // machine-wide (`scope:"all"`). Resuming clears whichever pause is active: the operator-wide
  // one first, else the task's. The UI waits for the pushed `operator.paused|resumed`/task state
  // and never resends on its own; an uncertain failure rereads once.
  const runPause = useCallback(
    async (scope: "all" | "task", taskId: string | null, pausedState: boolean) => {
      if (pauseBusy || taskForPage === null || taskForPage.state !== "running") return;
      setPauseBusy(true);
      setPauseError(null);
      const result = await pauseTaskApi(scope, taskId, pausedState, fetchFn);
      if (!mountedRef.current) return;
      setPauseBusy(false);
      if (result.kind !== "ok") {
        setPauseError(AI_COPY.pauseFailed);
        if (result.code === "task_unknown" || result.code === "task_ended" || result.code === "task_handed_over" || result.code === "timeout" || result.code === "network") {
          void loadTaskDetail(taskForPage.id);
          void loadTasks();
          void loadOperator();
        }
      }
    },
    [pauseBusy, taskForPage, fetchFn, loadTaskDetail, loadTasks, loadOperator]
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
  const toggleTaskPause = useCallback(() => {
    if (taskForPage === null) return;
    if (pausedForTask) return resumePausedTask();
    return runPause("task", taskForPage.id, true);
  }, [taskForPage, pausedForTask, resumePausedTask, runPause]);

  // ── Machine tab / window bodies ────────────────────────────────────────────────────────────
  // The terminal host stays mounted across tab/window switches so an open pty survives a look at
  // Files; the other destination bodies render only for the active tab/window.
  const terminalVisible = activeTab === "terminal";
  const terminalBody = (
    <div
      className="lf-terminal-host"
      hidden={!terminalVisible}
      data-lf-tab-body={terminalVisible ? "true" : undefined}
      data-lf-tab={terminalVisible ? "terminal" : undefined}
    >
      <div className="terminal-page lf-terminal-page">
        <section className="panel terminal-panel">
          <TerminalWorkspace
            key={grant.deviceId}
            grant={grant}
            visible={terminalVisible}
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
  const tabContent = (
    <>
      {terminalBody}
      {activeTab === "screen" && (
        <section className="lf-tab-panel" data-lf-tab-body="true" data-lf-tab="screen">
          <ScreenPage
            grant={grant}
            deviceId={selected.id}
            view={activeScreenView}
            onViewChange={(next) => {
              if (taskStage) focusWindow(next === "browser" ? "browser" : "screen");
              else setScreenView(next);
            }}
            deviceOnline={selected.online}
          />
        </section>
      )}
      {activeTab === "files" && (
        <section className="lf-tab-panel" data-lf-tab-body="true" data-lf-tab="files">
          <FilesPage grant={grant} deviceOnline={selected.online} />
        </section>
      )}
      {activeTab === "runs" && (
        <section className="lf-tab-panel" data-lf-tab-body="true" data-lf-tab="runs">
          <RunsPage grant={grant} focusRunId={null} deviceOnline={selected.online} />
        </section>
      )}
      {activeTab === "tools" && (
        <section className="lf-tab-panel" data-lf-tab-body="true" data-lf-tab="tools">
          <ToolsTab
            device={device}
            deviceOnline={selected.online}
            grant={grant}
            tool={openTool}
            onTool={setOpenTool}
            onMachine={() => goTab("machine")}
            onBrowser={() => {
              setScreenView("browser");
              goTab("screen");
            }}
          />
        </section>
      )}
      {activeTab === "machine" && (
        <section className="lf-tab-panel" data-lf-tab-body="true" data-lf-tab="machine">
          <SystemPage
            grant={grant}
            device={device}
            deviceOnline={selected.online}
            consoleStartedAt={null}
            consoleHealth={null}
            fleet={machineOptions.map((option) => ({ version: option.version }))}
            vitals={[]}
          />
        </section>
      )}
    </>
  );

  // The skip link is the page's first Tab stop (PRODUCT rule 8): it moves focus into the content
  // without changing the address, exactly like the hub shell's (App.tsx). The local route table owns
  // the hash, so letting the browser follow `#main` would leave an address the routes do not know.
  const skipLink = (
    <a
      className="skip-link"
      href="#main"
      onClick={(event) => {
        event.preventDefault();
        mainRef.current?.focus();
      }}
    >
      Skip to content
    </a>
  );

  // ── Onboarding: first run, not joined ───────────────────────────────────────────────────────
  if (onboarding) {
    return (
      <div className="lf-shell lf-shell-onboarding" data-lf-shell="true" data-group-state="local" data-onboarding="true">
        {skipLink}
        <main className="lf-onboarding-main" id="main" tabIndex={-1} data-lf-main="true" ref={mainRef}>
          <LocalOnboarding
            onUseAlone={useAlone}
            onCreate={() => setPanel("create")}
            onJoin={() => setPanel("join")}
          />
        </main>
        {panel !== null && (
          <LocalGroupPanel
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

  // The topbar pill: joined and readable is Online; a failed read degrades to Offline when cached
  // facts name a group; everything else is Local.
  const pillText = checking
    ? "Checking"
    : view.phase === "failed"
      ? view.joined
        ? "Offline"
        : "Local"
      : view.joined
        ? "Online"
        : "Local";
  const pillTone = checking ? "neutral" : pillText === "Online" ? "ok" : pillText === "Offline" ? "warn" : "neutral";

  // The data attribute old gates and the shell tests read: hostless phases fold into the four
  // shell states (`joined`, `local`, `unreachable` for a failed read, `checking`).
  const shellGroupState = checking
    ? "checking"
    : view.phase === "failed"
      ? "unreachable"
      : view.canReadFleet
        ? "joined"
        : "local";

  const groupChip = checking ? (
    <span className="lf-chip" data-lf-group-chip="true">
      Checking group
    </span>
  ) : (
    <button
      type="button"
      className={"lf-chip " + (view.chipTone === "warn" ? "lf-chip-warn" : "lf-chip-group")}
      data-lf-group-chip="true"
      data-lf-chip-tone={view.chipTone}
      data-lf-chip-kind={view.chipKind}
      onClick={() => openPanel("group")}
    >
      {view.chipKind === "group" || view.chipKind === "warn" ? (
        <span className={dotClass(view.chipTone)} aria-hidden="true" />
      ) : null}
      {view.chipLabel}
      <span className="lf-caret" aria-hidden="true">▾</span>
    </button>
  );

  const banners = (
    <div className="lf-stack" data-lf-banners="true">
      {syncError !== null && (
        <div className="lf-error" role="alert" data-lf-sync-error="true">
          <span>Sync did not run: {syncError}</span>
          <button type="button" className="lf-btn lf-btn-small" disabled={syncing} onClick={() => void syncNow()}>
            {syncing ? "Syncing…" : "Retry sync"}
          </button>
        </div>
      )}
      {view.banners.map((banner) => (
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
            <strong>{banner.title}</strong> {banner.body}
          </span>
          {banner.action !== null && (
            <button
              type="button"
              className="lf-btn lf-btn-small"
              data-lf-banner-action={banner.action}
              disabled={bannerBusy(banner)}
              onClick={() => openBannerAction(banner)}
            >
              {bannerBusy(banner) ? `${BANNER_ACTION_LABEL[banner.action]}…` : BANNER_ACTION_LABEL[banner.action]}
            </button>
          )}
        </div>
      ))}
    </div>
  );

  return (
    <div
      className="lf-shell"
      data-lf-shell="true"
      data-group-state={shellGroupState}
      data-lf-group-phase={checking ? "checking" : view.phase}
      data-lf-out-of-sync={view.outOfSync ? "true" : undefined}
      data-onboarding="false"
      data-lf-status-refresh-ms={refreshMs}
    >
      {skipLink}
      <header className="lf-topbar" data-lf-topbar="true">
        <div className="lf-topbar-left">
          <button
            type="button"
            className="lf-brand"
            data-lf-brand="true"
            aria-label="Summrise"
            title="Summrise"
            onClick={() => {
              if (hasGroup) goFleet("overview", "switch");
              else go({ kind: "machine", machine: "this", tab: "terminal" }, "switch");
            }}
          >
            <img src={logoUrl} alt="" width={26} height={26} />
            <span>Summrise</span>
          </button>
          <span className="lf-brand-sep" aria-hidden="true" />
          <div className="lf-breadcrumb" data-lf-breadcrumb="true" role="navigation" aria-label="Current location">
            <strong>{contextMachine.name}</strong>
            <span className="lf-crumb-sep" aria-hidden="true"> / </span>
            <span data-lf-breadcrumb-destination="true">
              {route.kind === "fleet" ? FLEET_PAGE_LABELS[route.page] : LOCAL_TAB_LABELS[effectiveRailTab]}
            </span>
          </div>
          {taskForPage !== null ? (
            <button
              type="button"
              className="lf-task-chip"
              data-lf-task-chip="true"
              title={`${AI_COPY.task} / ${taskForPage.title || AI_COPY.untitledTask}`}
              onClick={() => {
                setOpsOpen(true);
                const select = document.getElementById("lf-ops-task-select");
                if (select instanceof HTMLElement) select.focus();
                else document.querySelector<HTMLElement>("[data-lf-ops]")?.focus();
              }}
            >
              <span className="lf-task-chip-label">{AI_COPY.task} /{" "}</span>
              <span className="lf-task-chip-title">{taskForPage.title || AI_COPY.untitledTask}</span>
            </button>
          ) : null}
        </div>
        <div className="lf-topbar-actions">
          <div className="lf-topbar-machine" data-lf-topbar-machine="true">
            <label className="lf-visually-hidden" htmlFor="lf-topbar-machine-select">Machine</label>
            <select
              id="lf-topbar-machine-select"
              className="lf-machine-select"
              aria-label="Machine"
              data-lf-machine-selector="true"
              value={route.kind === "machine" ? activeMachineKey : contextMachine.key}
              onChange={(event) => selectMachine(event.target.value)}
            >
              {machineOptions.map((option) => (
                <option key={option.key} value={option.key}>
                  {option.name}
                </option>
              ))}
            </select>
          </div>
          {pendingApprovals.length > 0 && !selected.remote ? (
            <button
              type="button"
              className="lf-pending-chip"
              data-lf-pending-chip="true"
              onClick={() => {
                const target = document.querySelector<HTMLElement>("[data-lf-approval]");
                if (target !== null) target.scrollIntoView({ block: "nearest" });
                target?.querySelector<HTMLElement>("button")?.focus();
              }}
            >
              {AI_COPY.pendingChip(pendingApprovals.length)}
            </button>
          ) : null}
          {liveStatus !== "none" ? (
            <span className="lf-live-chip" data-lf-live-chip="true" data-lf-live={liveStatus} role="status">
              <span className="lf-live-dot" aria-hidden="true" />
              {liveStatus === "operating" ? (
                <>
                  {AI_COPY.aiOperating}{" "}
                  <span className="lf-live-time" data-lf-live-time="true">
                    {aiElapsedClock(aiElapsedMs(taskForPage?.startedAtMs ?? null, nowMs))}
                  </span>
                </>
              ) : liveStatus === "paused" ? (
                AI_COPY.aiPaused
              ) : liveStatus === "detached" ? (
                AI_COPY.aiDetached
              ) : (
                AI_COPY.observe
              )}
            </span>
          ) : null}
          {pauseError !== null ? (
            <span className="lf-topbar-error" role="alert" data-lf-pause-error="true">
              {pauseError}
            </span>
          ) : null}
          <span className={"lf-pill lf-pill-" + (pillTone === "ok" ? "ok" : pillTone === "warn" ? "warn" : "neutral")} data-lf-status="true">
            <span className={dotClass(pillTone)} aria-hidden="true" />
            {pillText}
          </span>
          {groupChip}
          {taskForPage !== null && taskForPage.state === "running" && !selected.remote ? (
            <button
              type="button"
              className="lf-topbar-btn lf-pause-btn"
              data-lf-pause="true"
              data-lf-pause-state={pausedForTask ? "paused" : "running"}
              disabled={pauseBusy}
              title={ai.operatorPaused ? AI_COPY.pauseAll : AI_COPY.pause}
              onClick={() => void toggleOperatorPause()}
            >
              {pausedForTask ? <PlayIcon size={11} /> : <PauseIcon size={11} />}
              {pauseBusy ? (pausedForTask ? AI_COPY.resumePending : AI_COPY.pausePending) : pausedForTask ? AI_COPY.resume : AI_COPY.pause}
            </button>
          ) : null}
          {/* A disclosure, not a menu: Escape closes it and returns focus to the summary, and the
              summary carries aria-expanded. The avatar's two entries are plain buttons. */}
          <details
            className="lf-avatar-menu"
            open={menuOpen}
            onKeyDown={(event) => {
              if (event.key !== "Escape" || !menuOpen) return;
              event.preventDefault();
              event.stopPropagation();
              setMenuOpen(false);
              menuSummaryRef.current?.focus();
            }}
          >
            <summary
              ref={menuSummaryRef}
              aria-label="Account menu"
              aria-expanded={menuOpen}
              data-lf-avatar="true"
              onClick={(event) => {
                event.preventDefault();
                setMenuOpen((open) => !open);
              }}
            >
              S
            </summary>
            <div className="lf-menu">
              <button type="button" onClick={() => openPanel("mcp")}>MCP access</button>
              <button type="button" onClick={() => openPanel("group")}>
                {hasGroup ? "Group panel" : "Create or join a group"}
              </button>
            </div>
          </details>
        </div>
      </header>

      <aside className="lf-rail" aria-label="Summrise navigation" data-lf-rail="true">
        <div className="lf-machine-card" data-lf-rail-machine="true">
          <label className="lf-machine-label" htmlFor="lf-machine-select">Machine</label>
          <select
            id="lf-machine-select"
            className="lf-machine-select"
            aria-label="Machine"
            data-lf-machine-selector="true"
            value={route.kind === "machine" ? activeMachineKey : contextMachine.key}
            onChange={(event) => selectMachine(event.target.value)}
          >
            {machineOptions.map((option) => (
              <option key={option.key} value={option.key}>
                {option.name}
              </option>
            ))}
          </select>
          <span className="lf-machine-sub">
            {route.kind === "machine" ? "" : "selected · "}
            {selected.remote ? (selected.online ? "Online" : "Offline") : view.joined && !readFailed ? "this machine · Online" : "this machine · Local"}
          </span>
        </div>

        <nav className="lf-nav" aria-label="Machine">
          <p className="lf-rail-label">Machine</p>
          {LOCAL_TABS.map((tab) => (
            <button
              key={tab}
              type="button"
              className="lf-nav-btn"
              data-lf-tab={tab}
              aria-label={LOCAL_TAB_LABELS[tab]}
              title={LOCAL_TAB_LABELS[tab]}
              aria-current={route.kind === "machine" && effectiveRailTab === tab ? "page" : undefined}
              onClick={() => goTab(tab)}
            >
              <RailIcon path={RAIL_ICONS[tab]} />
              <span>{LOCAL_TAB_LABELS[tab]}</span>
            </button>
          ))}
        </nav>

        {hasGroup && (
          <nav className="lf-nav" aria-label="Fleet">
            <p className="lf-rail-label">Fleet · group &ldquo;{groupName ?? "group"}&rdquo;</p>
            {FLEET_ORDER.map((page) => (
              <button
                key={page}
                type="button"
                className="lf-nav-btn"
                data-lf-fleet={page}
                aria-label={FLEET_PAGE_LABELS[page]}
                title={FLEET_PAGE_LABELS[page]}
                aria-current={route.kind === "fleet" && route.page === page ? "page" : undefined}
                onClick={() => goFleet(page)}
              >
                <RailIcon path={RAIL_ICONS[page]} />
                <span>{FLEET_PAGE_LABELS[page]}</span>
              </button>
            ))}
          </nav>
        )}

        <div
          className="lf-rail-foot"
          data-lf-rail-footer="true"
          data-lf-footer-title={checking ? "Checking" : view.footerTitle}
          data-lf-footer-sub={checking ? "" : view.footerSub}
        >
          {checking ? (
            <p className="lf-foot-meta">Checking group…</p>
          ) : view.phase === "local-only" ||
            view.phase === "removed" ||
            view.phase === "left" ||
            view.phase === "legacy-pending" ? (
            <>
              <p className="lf-foot-group" data-lf-footer-title="true">
                {view.footerTitle}
              </p>
              {view.phase !== "local-only" && (
                <p className="lf-foot-meta" data-lf-footer-sub="true">
                  {view.footerSub}
                </p>
              )}
              <button
                type="button"
                className="lf-link"
                data-lf-footer-create-join="true"
                onClick={() => openPanel("group")}
              >
                Create or join a group →
              </button>
            </>
          ) : (
            <>
              <p className="lf-foot-group" data-lf-footer-title="true">
                {view.footerTitle}
              </p>
              <p className="lf-foot-meta" data-lf-footer-sub="true">
                {view.footerSub}
              </p>
              {view.readFailed && (
                <button type="button" className="lf-link" onClick={() => openPanel("group")}>
                  Open group panel →
                </button>
              )}
            </>
          )}
        </div>
      </aside>

      <main className="lf-main" id="main" tabIndex={-1} data-lf-main="true" ref={mainRef}>
        {banners}
        {route.kind === "machine" ? (
          <div
            className="lf-workbench"
            data-lf-page="machine"
            data-lf-workbench="true"
            data-lf-window-mode={taskStage ? "task" : "tab"}
            data-lf-selected-machine={activeMachineKey}
          >
            <header className="lf-page-head lf-workbench-head">
              <div>
                <h1 className="lf-title" data-lf-page-title="true">
                  {hasGroup || selected.remote ? selected.name : "This machine"}
                </h1>
                <p className="lf-sub">{surfacePlainSentence(groupName, selected.remote, readFailed)}</p>
              </div>
              {selected.remote && (
                <p className="lf-sub lf-remote-note">
                  Selected machine: <strong>{selected.name}</strong> · {selected.online ? "Online" : "Offline"}
                </p>
              )}
            </header>

            <div className="lf-workspace" data-lf-workspace="true">
              <AiOpsSidebar
                ai={ai}
                selectedTaskId={selected.remote ? null : selectedTaskId}
                task={taskForPage}
                view={taskView}
                readState={selected.remote ? "ok" : tasksRead.state}
                remote={selected.remote}
                remoteListPending={selected.remote}
                liveStatus={liveStatus}
                feedState={live.state}
                operatorPaused={ai.operatorPaused}
                nowMs={nowMs}
                opsOpen={opsOpen}
                onToggleOps={() => setOpsOpen((open) => !open)}
                onSelectTask={selectTask}
                onFocusWindow={taskStage ? focusWindow : undefined}
                onOpenAccess={() => openPanel("mcp")}
                onRetry={() => void loadTasks()}
                approvals={selected.remote ? [] : pendingApprovals}
                onDecide={selected.remote ? undefined : (id, decision) => void onDecide(id, decision)}
                decidingApprovalId={decidingApprovalId}
                decisionError={decisionError}
                onPauseTask={selected.remote || taskForPage === null ? undefined : () => void toggleTaskPause()}
                onResumeTask={selected.remote || taskForPage === null ? undefined : () => void toggleTaskPause()}
                pauseBusy={pauseBusy}
                pauseError={pauseError}
              />
              <div className="lf-stagewrap" data-lf-stagewrap="true">
                <WindowStage
                  mode={taskStage ? "task" : "tab"}
                  tab={activeTab}
                  tabLabel={LOCAL_TAB_LABELS[activeTab]}
                  tabBody={tabContent}
                  task={taskForPage}
                  taskView={taskView}
                  windows={taskStage ? taskWindows : ["browser", "terminal", "files", "runs"]}
                  focusedWindow={focusedWindow}
                  activeDockWindow={activeDockWindow}
                  follow={follow}
                  onFocusWindow={focusWindow}
                  onDockWindow={onDockWindow}
                  onToggleFollow={() => {
                    if (follow) {
                      setLockedWindow(focusedWindow);
                      setFollow(false);
                    } else {
                      setFollow(true);
                      setLockedWindow(null);
                    }
                  }}
                  remote={selected.remote}
                  paused={pausedForTask}
                  liveStatus={liveStatus}
                  pendingApprovals={selected.remote ? 0 : pendingApprovals.length}
                  onEscapePause={
                    taskStage && taskForPage !== null && taskForPage.state === "running" && !selected.remote && !pausedForTask
                      ? () => void toggleTaskPause()
                      : undefined
                  }
                />
              </div>
            </div>
          </div>
        ) : (
          <div className="lf-main-scroll" data-lf-fleet-scroll="true">
            <FleetPage
              page={route.page}
              groupName={groupName ?? "group"}
              syncBadge={
                <span className="lf-muted" data-lf-fleet-sync={view.sync.state}>
                  {view.syncLine}
                </span>
              }
            >
              <>
                {status !== null && route.page === "overview" && (
                  <LocalOverview
                    status={status}
                    view={view}
                    thisId={thisId}
                    thisName={facts.name}
                    fleet={fleetRead}
                    fetchFn={fetchFn}
                    onRetryFleet={() => void loadFleet()}
                    onOpenMachine={openMachine}
                    onOpenAddMachine={() => openPanel("add")}
                    onOpenProposals={() => openPanel("proposals")}
                    onOpenRecovery={() => openPanel("recovery")}
                    onOpenActivity={() => goFleet("activity")}
                    onOpenAccess={() => goFleet("access")}
                  />
                )}
                {status !== null && route.page === "machines" && (
                  <LocalMachines
                    status={status}
                    view={view}
                    thisId={thisId}
                    thisName={facts.name}
                    fleet={fleetRead}
                    fetchFn={fetchFn}
                    onRetryFleet={() => void loadFleet()}
                    onOpenMachine={openMachine}
                    onOpenAddMachine={() => openPanel("add")}
                    onOpenProposals={() => openPanel("proposals")}
                    onOpenRecovery={() => openPanel("recovery")}
                    onOpenGroupPanel={() => openPanel("group")}
                    onChanged={() => {
                      void refreshAfterChange();
                    }}
                  />
                )}
                {status !== null && route.page === "activity" && (
                  <LocalActivity
                    status={status}
                    view={view}
                    thisId={thisId}
                    thisName={facts.name}
                    fleet={fleetRead}
                    fetchFn={fetchFn}
                    onRefresh={() => {
                      void refreshAfterChange();
                    }}
                    onOpenMachine={openMachine}
                  />
                )}
                {status !== null && route.page === "access" && (
                  <LocalAccess
                    status={status}
                    view={view}
                    thisId={thisId}
                    thisName={facts.name}
                    localEndpoint={localEndpoint}
                    tokenFile={snapshot?.tokenFile ?? null}
                    tokenCommand={snapshot?.tokenCommand ?? null}
                    groupEndpoint={groupEndpoint}
                    fetchFn={fetchFn}
                    onChanged={() => {
                      void refreshAfterChange();
                    }}
                    onOpenGroupPanel={() => openPanel("group")}
                    onOpenRecovery={() => openPanel("recovery")}
                    onOpenActivity={() => goFleet("activity")}
                  />
                )}
              </>
            </FleetPage>
          </div>
        )}
        {refreshing && (
          <p className="sr-only" role="status">Checking the group…</p>
        )}
      </main>

      {panel !== null && (
        <LocalGroupPanel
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
