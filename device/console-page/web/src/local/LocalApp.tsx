/**
 * The local-first operator page (design 2026-12-17 §3): one local origin, no sign-in, no operator
 * token, no cookie, and no Fleet reads until this machine belongs to a group.
 *
 * The page is four facts and their derivations (design §6): membership (checking / not joined /
 * joined / unreachable with cached facts), the address route, the remembered last route, and the
 * selected machine. Everything else is drawn from those:
 *   - rail: MACHINE (Terminal, Screen, Files, Runs, Tools, Machine) + FLEET only while joined;
 *   - topbar: machine / surface breadcrumb, one status pill, the group chip, the avatar menu;
 *   - onboarding: Use this machine only / Create a group / Join a group on first run;
 *   - group panel: facts, members, MCP endpoints and admin-gated actions;
 *   - six machine tabs, reused from the existing page components through the same `Grant` shape;
 *   - Fleet pages: Overview, Machines, Activity, Access, each with bounded reads and Retry.
 *
 * A local tab never waits on a group read: the group probe runs beside the machine workspace and
 * its failure only changes the group chip/panel and the Fleet pages. The local machine's tool calls
 * go to `POST /api/local/mcp` (raw JSON-RPC) through the transport switch in `localDoor.ts`.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Device, Session } from "../api";
import { noteLocalScope } from "../deviceLocal";
import { FilesPage } from "../FilesPage";
import { enterLocalDoor, leaveLocalDoor } from "../localDoor";
import { readRememberedRoute, resolveHash, routeHash, writeCachedGroup, writeOnboarded, writeRememberedRoute, DEFAULT_LOCAL_HASH, FLEET_PAGE_LABELS, LOCAL_TABS, LOCAL_TAB_LABELS, machineKey, readCachedGroup, readOnboarded } from "../localRoutes";
import type { LocalRoute, LocalTab } from "../localRoutes";
import logoUrl from "../logo.svg";
import {
  localMachineFacts,
  mergeGroupFacts,
  parseGroupInfo,
  readGroupAudit,
  readGroupFleet,
  readGroupStatus,
  readLocalSnapshot,
  unreachableReasonDetail,
  type FetchLike,
  type GroupAuditLine,
  type GroupInfo,
  type GroupMachine,
  type GroupStatusRead,
  type LocalSnapshot
} from "../localApi";
import { navigate } from "../navigation";
import { RunsPage } from "../RunsPage";
import { ScreenPage } from "../ScreenPage";
import { SystemPage } from "../SystemPage";
import { TerminalWorkspace } from "../TerminalWorkspace";
import { ToolsTab } from "../ToolsTab";
import type { Grant } from "../terminal";
import { useLiveActivity } from "../useLiveActivity";
import {
  emptyGroupList,
  FleetPage,
  LocalAccess,
  LocalActivity,
  LocalMachines,
  LocalOverview,
  roleLabel,
  type GroupListState
} from "./LocalFleet";
import { LocalGroupPanel, LocalOnboarding, type LocalGroupState, type PanelView } from "./LocalGroup";
import "./local.css";

const defaultFetch: FetchLike = (input, init) => fetch(input, init);

/**
 * How often the page re-checks membership while joined. The host going down while the page stays
 * open must flip the page to the cached unreachable state without waiting for a manual Retry, and
 * the same read runs on window focus / visibility change. Tests inject a short interval through
 * the `statusRefreshMs` prop (or drive the focus event directly).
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

function surfacePlainSentence(group: GroupInfo | null, remote: boolean, reachable = true): string {
  if (group === null) {
    return remote
      ? "A group machine; the group host is not answering right now, so its tabs may fail until it returns."
      : "Works directly on this machine with no group and no sign-in. Full six tabs are local.";
  }
  if (!reachable) {
    return remote
      ? `A machine in group "${group.name}" reached through this machine's group proxy; the group host is not answering right now.`
      : `This machine belongs to group "${group.name}", but the group host is not answering right now. Local tabs keep working; cached facts stay in the group panel.`;
  }
  if (remote) {
    return `A machine in group "${group.name}" reached through this machine's group proxy. Local tabs stay available.`;
  }
  return `Same page, same origin: machine tabs always work; Fleet appears because this machine joined group "${group.name}".`;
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

  // ── Membership: checking -> local | joined | unreachable (with cached facts) ───────────────
  const [groupState, setGroupState] = useState<LocalGroupState>({ state: "checking" });
  const [snapshot, setSnapshot] = useState<LocalSnapshot | null>(null);
  const [onboarded, setOnboarded] = useState<boolean>(() => readOnboarded());
  const [panel, setPanel] = useState<PanelView | null>(null);
  const [hash, setHash] = useState<string>(() => initialHash());
  const [selectedKey, setSelectedKey] = useState<string>("this");
  const [screenView, setScreenView] = useState<"desktop" | "browser">("desktop");
  const [openTool, setOpenTool] = useState<string | null>(null);
  const [fleet, setFleet] = useState<GroupListState<GroupMachine>>(emptyGroupList());
  const [audit, setAudit] = useState<GroupListState<GroupAuditLine>>(emptyGroupList());
  const [groupRefreshing, setGroupRefreshing] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const statusFlight = useRef<Promise<GroupStatusRead> | null>(null);
  const mountedRef = useRef(true);
  const fleetSeq = useRef(0);
  const auditSeq = useRef(0);
  const menuSummaryRef = useRef<HTMLElement | null>(null);
  const mainRef = useRef<HTMLElement | null>(null);

  const group = groupState.state === "joined" ? groupState.group : null;
  const joined = group !== null;
  // Cached facts keep the group context (rail Fleet nav, group chip, panel) visible while the host
  // is unreachable; `joined` still gates the group reads, so nothing is fetched from a dead host.
  const cachedGroup = groupState.state === "unreachable" ? groupState.group : null;
  const groupContext = group ?? cachedGroup;
  const hasGroup = groupContext !== null;
  const onboarding = !onboarded && groupState.state === "local";

  /** One status read at a time: boot, Retry, focus and post-action reads share the in-flight one. */
  const readStatus = useCallback((): Promise<GroupStatusRead> => {
    if (statusFlight.current === null) {
      statusFlight.current = readGroupStatus(fetchFn).finally(() => {
        statusFlight.current = null;
      });
    }
    return statusFlight.current;
  }, [fetchFn]);

  const loadFleet = useCallback(async () => {
    const seq = ++fleetSeq.current;
    setFleet((current) => ({ ...current, state: "loading", reason: null }));
    const result = await readGroupFleet(fetchFn);
    if (seq !== fleetSeq.current) return;
    if (result.kind === "ok") setFleet({ state: "ready", items: result.machines, reason: null });
    else if (result.kind === "unavailable") setFleet({ state: "unavailable", items: [], reason: null });
    else setFleet({ state: "failed", items: [], reason: result.reason });
  }, [fetchFn]);

  const loadAudit = useCallback(async () => {
    const seq = ++auditSeq.current;
    setAudit((current) => ({ ...current, state: "loading", reason: null }));
    const result = await readGroupAudit(50, fetchFn);
    if (seq !== auditSeq.current) return;
    if (result.kind === "ok") setAudit({ state: "ready", items: result.lines, reason: null });
    else if (result.kind === "unavailable") setAudit({ state: "unavailable", items: [], reason: null });
    else setAudit({ state: "failed", items: [], reason: result.reason });
  }, [fetchFn]);

  /**
   * Apply one membership answer. `joined` carries live facts; `unreachable` (the proxy's 200
   * `{joined:true, reachable:false}`) keeps the cached facts from the answer merged over the local
   * cache and is never treated as joined, so live Fleet reads stay suppressed; `not_joined` returns
   * to local only; a transport failure is unreachable from the last confirmed cache.
   */
  const applyStatus = useCallback(
    (result: GroupStatusRead, reloadFleet = false) => {
      if (result.kind === "joined") {
        setGroupState({ state: "joined", group: result.group });
        writeCachedGroup(result.group);
        // A machine that is in a group has passed first-run setup even if the flag was cleared.
        setOnboarded(true);
        writeOnboarded(true);
        if (reloadFleet) {
          void loadFleet();
          void loadAudit();
        }
        return;
      }
      if (result.kind === "not_joined") {
        setGroupState({ state: "local" });
        writeCachedGroup(null);
        return;
      }
      if (result.kind === "unreachable") {
        // The reachable:false answer is authoritative for name/address/role; the page's own cache
        // still carries the group id and member list the proxy could not echo while the host is down.
        const info = mergeGroupFacts(result.group, parseGroupInfo(readCachedGroup()));
        if (info !== null) writeCachedGroup(info);
        setGroupState({ state: "unreachable", group: info, reason: result.reason });
        return;
      }
      setGroupState({
        state: "unreachable",
        group: parseGroupInfo(readCachedGroup()),
        reason: result.reason
      });
    },
    [loadFleet, loadAudit]
  );

  const loadGroup = useCallback(
    async (mode: "initial" | "retry" | "refresh" = "initial") => {
      // A background refresh skips when a read is already in flight; boot/retry ride the same
      // promise instead of opening a second request, so status reads never overlap.
      if (mode === "refresh" && statusFlight.current !== null) return;
      if (mode === "initial") setGroupState({ state: "checking" });
      else if (mode === "retry") setGroupRefreshing(true);
      let result: GroupStatusRead;
      try {
        result = await readStatus();
      } catch (cause) {
        result = { kind: "failed", reason: cause instanceof Error ? cause.message : String(cause) };
      } finally {
        if (mode === "retry") setGroupRefreshing(false);
      }
      if (!mountedRef.current) return;
      applyStatus(result);
    },
    [applyStatus, readStatus]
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
  // let a host that goes down while the page is open flip to the cached unreachable state with no
  // manual Retry. A hidden tab skips ticks, unmount clears the timer and listeners, and the shared
  // in-flight read above keeps a tick from overlapping a foreground refresh.
  useEffect(() => {
    if (!joined) return;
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
  }, [joined, refreshMs, loadGroup]);

  // The local snapshot only feeds the Access/MCP card and the version fallback; failure is null.
  useEffect(() => {
    let live = true;
    void readLocalSnapshot(fetchFn).then((read) => {
      if (live && read !== null) setSnapshot(read);
    });
    return () => {
      live = false;
    };
  }, [fetchFn]);

  // Fleet reads run only while joined; a failed group read never blocks a machine tab.
  useEffect(() => {
    if (!joined) {
      setFleet(emptyGroupList());
      setAudit(emptyGroupList());
      return;
    }
    void loadFleet();
    void loadAudit();
  }, [joined, group?.id, loadFleet, loadAudit]);

  const applyJoined = useCallback((info: GroupInfo) => {
    setGroupState({ state: "joined", group: info });
    writeCachedGroup(info);
    setOnboarded(true);
    writeOnboarded(true);
  }, []);

  const refreshAfterChange = useCallback(async () => {
    let result: GroupStatusRead;
    try {
      result = await readStatus();
    } catch (cause) {
      result = { kind: "failed", reason: cause instanceof Error ? cause.message : String(cause) };
    }
    if (!mountedRef.current) return;
    applyStatus(result, true);
  }, [applyStatus, readStatus]);

  // ── Address: one derived route, remembered locally, legacy hashes redirected ────────────────
  // Fleet routing follows group context (joined or cached-unreachable) so a Fleet bookmark survives
  // a host outage and lands on the explicit error page; `joined` alone gates the live reads.
  const derived = useMemo(() => resolveHash(hash, { joined: hasGroup }), [hash, hasGroup]);
  const route: LocalRoute = derived.route ?? { kind: "machine", machine: "this", tab: "terminal" };
  const canonical = derived.canonical ?? DEFAULT_LOCAL_HASH;

  const go = useCallback((next: LocalRoute, mode: "switch" | "enter" = "switch") => {
    const nextHash = routeHash(next);
    setHash(nextHash);
    navigate(mode, nextHash);
  }, []);

  useEffect(() => {
    if (groupState.state === "checking") return;
    writeRememberedRoute(canonical);
  }, [groupState.state, canonical]);

  // Browser Back/Forward and in-page anchors: a known fragment moves the page; an unknown one
  // (`#updates`, `#main`) leaves the screen where it is.
  useEffect(() => {
    const onHash = () => {
      const next = window.location.hash;
      const resolved = resolveHash(next, { joined: hasGroup });
      if (!resolved.known || resolved.canonical === null) return;
      setHash(next);
    };
    window.addEventListener("hashchange", onHash);
    window.addEventListener("popstate", onHash);
    return () => {
      window.removeEventListener("hashchange", onHash);
      window.removeEventListener("popstate", onHash);
    };
  }, [hasGroup]);

  // ── Machines: this machine plus the group's machines when joined ────────────────────────────
  const machineOptions = useMemo<MachineOption[]>(() => {
    const options: MachineOption[] = [
      {
        key: "this",
        id: thisId,
        name: facts.name,
        online: true,
        version: facts.version ?? snapshot?.version ?? null,
        role: groupContext !== null ? roleLabel(groupContext.role) : "",
        remote: false
      }
    ];
    if (groupContext === null) return options;
    const remote: { id: string; name: string; online: boolean; version: string | null; role: string }[] =
      fleet.state === "ready" && fleet.items.length > 0
        ? fleet.items.map((machine) => ({
            id: machine.id,
            name: machine.name,
            online: machine.online,
            version: machine.version,
            role: machine.role ?? "member"
          }))
        : groupContext.members.map((member) => ({
            id: member.id,
            name: member.name,
            online: member.online,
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
  }, [thisId, facts.name, facts.version, snapshot, groupContext, fleet]);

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

  // Settle the address on its canonical spelling once membership is known: a `#fleet/...` bookmark
  // on a not-joined machine lands on this machine's Terminal, and a stale remote key falls back to
  // this machine. The remembered route keeps the canonical spelling written above.
  useEffect(() => {
    if (groupState.state === "checking") return;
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
  }, [groupState.state, canonical, derived.known, hash, route, effectiveMachine.key]);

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

  const localEndpoint = snapshot?.mcpEndpoint ?? group?.mcpLocal ?? `${window.location.origin}/mcp`;
  const groupEndpoint = group?.mcpGroup ?? `${window.location.origin}/mcp/all`;

  const openPanel = (view: PanelView) => {
    setMenuOpen(false);
    setPanel(view);
  };
  const goTab = (tab: LocalTab) => {
    setOpenTool(null);
    go({ kind: "machine", machine: activeMachineKey, tab }, "switch");
  };
  const goFleet = (page: "overview" | "machines" | "activity" | "access", mode: "switch" | "enter" = "switch") => {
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
  const leaveGroup = () => {
    setGroupState({ state: "local" });
    writeCachedGroup(null);
    setPanel(null);
    go({ kind: "machine", machine: "this", tab: "terminal" }, "enter");
  };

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
            groupState={groupState}
            facts={facts}
            snapshot={snapshot}
            localEndpoint={localEndpoint}
            groupEndpoint={groupEndpoint}
            fetchFn={fetchFn}
            onClose={() => setPanel(null)}
            onRetryStatus={() => void loadGroup("retry")}
            onJoined={(info) => {
              applyJoined(info);
              setPanel(null);
              go({ kind: "fleet", page: "overview" }, "enter");
            }}
            onLeft={leaveGroup}
            onChanged={() => refreshAfterChange()}
          />
        )}
      </div>
    );
  }

  const groupStatusValue = groupState.state;
  // The proxy's 200 `reachable:false` has no message of its own ("host not answering" is the whole
  // statement); a transport failure's reason is worth showing in parentheses.
  const downReason = groupState.state === "unreachable" ? unreachableReasonDetail(groupState.reason) : "";
  const downDetail = downReason !== "" ? ` (${downReason})` : "";
  const groupChip =
    group !== null ? (
      <button type="button" className="lf-chip lf-chip-group" data-lf-group-chip="true" onClick={() => openPanel("group")}>
        <span className="lf-dot lf-dot-ok" aria-hidden="true" />
        Group: {group.name}
        <span className="lf-caret" aria-hidden="true">▾</span>
      </button>
    ) : groupState.state === "unreachable" && groupState.group !== null ? (
      <button type="button" className="lf-chip lf-chip-warn" data-lf-group-chip="true" onClick={() => openPanel("group")}>
        <span className="lf-dot lf-dot-warn" aria-hidden="true" />
        Group unreachable
        <span className="lf-caret" aria-hidden="true">▾</span>
      </button>
    ) : groupState.state === "checking" ? (
      <span className="lf-chip" data-lf-group-chip="true">
        Checking group
      </span>
    ) : (
      <button type="button" className="lf-chip lf-chip-group" data-lf-group-chip="true" onClick={() => openPanel("group")}>
        Local only
        <span className="lf-caret" aria-hidden="true">▾</span>
      </button>
    );

  return (
    <div
      className="lf-shell"
      data-lf-shell="true"
      data-group-state={groupStatusValue}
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
            {selected.remote ? (selected.online ? "Online" : "Offline") : group !== null ? "this machine · Online" : "this machine · Local"}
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
            <p className="lf-rail-label">Fleet · group &ldquo;{groupContext.name}&rdquo;</p>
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

        <div className="lf-rail-foot" data-lf-rail-footer="true">
          {group !== null ? (
            <>
              <p className="lf-foot-group">Group: {group.name}</p>
              <p className="lf-foot-meta">Group address: {group.host}</p>
              <p className="lf-foot-meta">
                {roleLabel(group.role)} · {group.members.length} machine{group.members.length === 1 ? "" : "s"}
              </p>
            </>
          ) : groupState.state === "unreachable" && groupState.group !== null ? (
            <>
              <p className="lf-foot-group">Group: {groupState.group.name}</p>
              {groupState.group.host !== "—" && (
                <p className="lf-foot-meta">Group address: {groupState.group.host}</p>
              )}
              <p className="lf-foot-meta lf-foot-warn">Unreachable · cached info</p>
              <button type="button" className="lf-link" onClick={() => openPanel("group")}>
                Open group panel →
              </button>
            </>
          ) : (
            <>
              <p className="lf-foot-meta">Not in a group</p>
              <button
                type="button"
                className="lf-link"
                data-lf-footer-create-join="true"
                onClick={() => openPanel("group")}
              >
                Create or join a group →
              </button>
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
          <span
            className={
              "lf-pill " +
              (group !== null ? "lf-pill-ok" : groupState.state === "unreachable" && groupState.group !== null ? "lf-pill-warn" : "lf-pill-neutral")
            }
            data-lf-status="true"
          >
            <span
              className={
                "lf-dot " +
                (group !== null ? "lf-dot-ok" : groupState.state === "unreachable" && groupState.group !== null ? "lf-dot-warn" : "lf-dot-neutral")
              }
              aria-hidden="true"
            />
            {group !== null ? "Online" : groupState.state === "unreachable" && groupState.group !== null ? "Offline" : "Local"}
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
        {route.kind === "machine" ? (
          <div className="lf-page" data-lf-page="machine" data-lf-selected-machine={activeMachineKey}>
            <header className="lf-page-head">
              <div>
                <h1 className="lf-title" data-lf-page-title="true">
                  {hasGroup || selected.remote ? selected.name : "This machine"}
                </h1>
                <p className="lf-sub">{surfacePlainSentence(groupContext, selected.remote, groupState.state === "joined")}</p>
              </div>
              {selected.remote && (
                <p className="lf-sub lf-remote-note">
                  Selected machine: <strong>{selected.name}</strong> · {selected.online ? "Online" : "Offline"}
                </p>
              )}
            </header>

            {groupState.state === "unreachable" && (
              <div className="lf-error" role="alert" data-lf-host-down="true">
                <span>
                  The group host is not answering right now{downDetail}. Local machine tabs keep working; cached
                  group facts stay in the group panel.
                </span>
                <button
                  type="button"
                  className="lf-btn lf-btn-small"
                  disabled={groupRefreshing}
                  onClick={() => void loadGroup("retry")}
                >
                  {groupRefreshing ? "Retrying…" : "Retry"}
                </button>
              </div>
            )}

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
          <FleetPage page={route.page} group={groupContext!}>
            {group === null ? (
              <div className="lf-stack" data-lf-fleet-page={route.page} data-lf-fleet-unreachable="true">
                <div className="lf-error" role="alert" data-lf-fleet-error="true">
                  <span>
                    The group host is not answering right now{downDetail}. Cached group facts stay in the
                    group panel; Fleet reads resume when the host returns.
                  </span>
                  <button
                    type="button"
                    className="lf-btn lf-btn-small"
                    disabled={groupRefreshing}
                    onClick={() => void loadGroup("retry")}
                  >
                    {groupRefreshing ? "Retrying…" : "Retry"}
                  </button>
                </div>
              </div>
            ) : (
              <>
            {route.page === "overview" && (
              <LocalOverview
                group={group!}
                thisId={thisId}
                thisName={facts.name}
                machines={fleet.items.length > 0 ? fleet.items : fallbackMachines(group!)}
                fleet={fleet}
                fleetReason={fleet.reason}
                audit={audit}
                auditReason={audit.reason}
                onRetryFleet={() => void loadFleet()}
                onRetryAudit={() => void loadAudit()}
                onOpenMachine={openMachine}
                onAddMachine={() => openPanel("add")}
              />
            )}
            {route.page === "machines" && (
              <LocalMachines
                group={group!}
                thisId={thisId}
                machines={fleet.items.length > 0 ? fleet.items : fallbackMachines(group!)}
                fleet={fleet}
                fleetReason={fleet.reason}
                onRetryFleet={() => void loadFleet()}
                onOpenMachine={openMachine}
                onAddMachine={() => openPanel("add")}
                onChanged={() => refreshAfterChange()}
                fetchFn={fetchFn}
              />
            )}
            {route.page === "activity" && (
              <LocalActivity
                group={group!}
                machines={fleet.items.length > 0 ? fleet.items : fallbackMachines(group!)}
                audit={audit}
                auditReason={audit.reason}
                onRetryAudit={() => void loadAudit()}
              />
            )}
            {route.page === "access" && (
              <LocalAccess
                group={group!}
                localEndpoint={localEndpoint}
                tokenFile={snapshot?.tokenFile ?? null}
                tokenCommand={snapshot?.tokenCommand ?? null}
                groupEndpoint={groupEndpoint}
                fetchFn={fetchFn}
                onChanged={() => refreshAfterChange()}
                onOpenGroupPanel={() => openPanel("group")}
              />
            )}
              </>
            )}
          </FleetPage>
        )}
        {groupRefreshing && (
          <p className="sr-only" role="status">Checking the group…</p>
        )}
      </main>

      {panel !== null && (
        <LocalGroupPanel
          view={panel}
          groupState={groupState}
          facts={facts}
          snapshot={snapshot}
          localEndpoint={localEndpoint}
          groupEndpoint={groupEndpoint}
          fetchFn={fetchFn}
          onClose={() => setPanel(null)}
          onRetryStatus={() => void loadGroup("retry")}
          onJoined={(info) => {
            applyJoined(info);
            setPanel(null);
            go({ kind: "fleet", page: "overview" }, "enter");
          }}
          onLeft={leaveGroup}
          onChanged={() => refreshAfterChange()}
        />
      )}
    </div>
  );
}

/** Before `/api/group/fleet` answers, the membership list in `/api/group/status` is the machine list. */
function fallbackMachines(group: GroupInfo): GroupMachine[] {
  return group.members.map((member) => ({
    id: member.id,
    name: member.name,
    online: member.online,
    version: null,
    lastSeenMs: member.lastSeenMs,
    role: member.role
  }));
}

/** Test seam: clear the local page's transport scope (localDoor/deviceLocal) between cases. */
export function resetLocalPageForTest(): void {
  leaveLocalDoor();
  noteLocalScope("hub");
}
