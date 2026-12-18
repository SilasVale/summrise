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
  resolveHash,
  routeHash,
  writeOnboarded,
  writeRememberedRoute,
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
  hostlessStatusFromLegacy,
  localMachineFacts,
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
import { useLiveActivity } from "../useLiveActivity";
import {
  FleetPage,
  LocalAccess,
  LocalActivity,
  LocalMachines,
  LocalOverview,
  roleLabel
} from "./LocalFleet";
import { LocalGroupPanel, LocalOnboarding, type PanelView } from "./LocalGroup";
import "./local.css";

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

  const go = useCallback((next: LocalRoute, mode: "switch" | "enter" = "switch") => {
    const nextHash = routeHash(next);
    setHash(nextHash);
    navigate(mode, nextHash);
  }, []);

  useEffect(() => {
    if (!checked) return;
    writeRememberedRoute(canonical);
  }, [checked, canonical]);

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

  // The machine's own live feed for the Terminal rail and Machine facts. `/events` is the local
  // entry's self-scoped stream; the page passes no hub reread, so no `/audit` read is ever issued.
  const live = useLiveActivity(true, undefined, 0);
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
  const goTab = (tab: LocalTab) => {
    setOpenTool(null);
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
    if (route.kind !== "machine") go({ kind: "machine", machine: "this", tab: "terminal" }, "enter");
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
      <aside className="lf-rail" aria-label="Summrise navigation">
        <button
          type="button"
          className="lf-brand"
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

        <div className="lf-machine-card">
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
              aria-current={route.kind === "machine" && route.tab === tab ? "page" : undefined}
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

      <header className="lf-topbar">
        <div className="lf-breadcrumb" data-lf-breadcrumb="true" role="navigation" aria-label="Current location">
          <strong>{contextMachine.name}</strong>
          <span className="lf-crumb-sep" aria-hidden="true"> / </span>
          <span>
            {route.kind === "fleet"
              ? FLEET_PAGE_LABELS[route.page]
              : LOCAL_TAB_LABELS[route.tab]}
          </span>
        </div>
        <div className="lf-topbar-actions">
          <span className={"lf-pill lf-pill-" + (pillTone === "ok" ? "ok" : pillTone === "warn" ? "warn" : "neutral")} data-lf-status="true">
            <span className={dotClass(pillTone)} aria-hidden="true" />
            {pillText}
          </span>
          {groupChip}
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

      <main className="lf-main" id="main" tabIndex={-1} data-lf-main="true" ref={mainRef}>
        {banners}
        {route.kind === "machine" ? (
          <div className="lf-page" data-lf-page="machine" data-lf-selected-machine={activeMachineKey}>
            <header className="lf-page-head">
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

            <nav className="lf-tabs" aria-label="Machine workspace">
              {LOCAL_TABS.map((tab) => (
                <button
                  key={tab}
                  type="button"
                  className={"lf-tab" + (route.tab === tab ? " is-active" : "")}
                  data-lf-workspace-tab={tab}
                  aria-current={route.tab === tab ? "page" : undefined}
                  onClick={() => goTab(tab)}
                >
                  {LOCAL_TAB_LABELS[tab]}
                </button>
              ))}
            </nav>

            <div className="lf-terminal-host" hidden={route.tab !== "terminal"} data-lf-tab-body={route.tab === "terminal" ? "true" : undefined} data-lf-tab={route.tab === "terminal" ? "terminal" : undefined}>
              <div className="terminal-page lf-terminal-page">
                <section className="panel terminal-panel">
                  <TerminalWorkspace
                    key={grant.deviceId}
                    grant={grant}
                    visible={route.tab === "terminal"}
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

            {route.tab === "screen" && (
              <section className="lf-tab-panel" data-lf-tab-body="true" data-lf-tab="screen">
                <ScreenPage
                  grant={grant}
                  deviceId={selected.id}
                  view={screenView}
                  onViewChange={setScreenView}
                  deviceOnline={selected.online}
                />
              </section>
            )}
            {route.tab === "files" && (
              <section className="lf-tab-panel" data-lf-tab-body="true" data-lf-tab="files">
                <FilesPage grant={grant} deviceOnline={selected.online} />
              </section>
            )}
            {route.tab === "runs" && (
              <section className="lf-tab-panel" data-lf-tab-body="true" data-lf-tab="runs">
                <RunsPage grant={grant} focusRunId={null} deviceOnline={selected.online} />
              </section>
            )}
            {route.tab === "tools" && (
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
            {route.tab === "machine" && (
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
          </div>
        ) : (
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
