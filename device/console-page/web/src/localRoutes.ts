/**
 * The local-first page's address table (design 2026-12-17 §3.2).
 *
 * One local origin, one hash tree:
 *   #machine/<machine>/<tab>   tab ∈ terminal|screen|files|runs|tools|machine
 *   #fleet/<page>              page ∈ overview|machines|activity (only while joined)
 *   #access                    (always available, local page settings)
 *
 * `<machine>` is `this` for this machine or the short (first 12 characters) id of a group
 * machine. Legacy hashes keep working as named redirects, and the last valid route is remembered
 * locally per machine; the first run lands on `#machine/this/terminal`.
 *
 * This module is pure (localStorage is the only side effect, behind guards and try/catch) so the
 * route table and the remembered-route rule are testable without rendering the page.
 */

import { parseHostlessStatus, type HostlessStatus } from "./local/localGroupModel";

export type LocalTab = "terminal" | "screen" | "files" | "runs" | "tools" | "machine";
export type FleetPage = "overview" | "machines" | "activity";

export const LOCAL_TABS: readonly LocalTab[] = [
  "terminal",
  "screen",
  "files",
  "runs",
  "tools",
  "machine"
];

export const LOCAL_TAB_LABELS: Record<LocalTab, string> = {
  terminal: "Terminal",
  screen: "Screen",
  files: "Files",
  runs: "Runs",
  tools: "Tools",
  machine: "Machine"
};

export const FLEET_PAGES: readonly FleetPage[] = ["overview", "machines", "activity"];

export const FLEET_PAGE_LABELS: Record<FleetPage, string> = {
  overview: "Overview",
  machines: "Machines",
  activity: "Activity"
};

export type LocalRoute =
  | { kind: "machine"; machine: string; tab: LocalTab }
  | { kind: "fleet"; page: FleetPage }
  | { kind: "access" };

/** Access is a local page setting, always available whether or not this machine is joined. */
export const ACCESS_HASH = "#access";

/** The first-run landing and the fallback for every unknown or not-joined Fleet address. */
export const DEFAULT_LOCAL_HASH = "#machine/this/terminal";

export const ONBOARDED_KEY = "summrise.local.onboarded";
export const REMEMBERED_ROUTE_KEY = "summrise.local.route";
export const CACHED_GROUP_KEY = "summrise.local.group";
/**
 * The selected AI task id (design/page.md §1.2, §3.1): page state, not an address. `null` (key
 * absent) means no task is selected; the page falls back to the newest running/handed-over task on
 * boot. No task deep link — the address still records a position only.
 */
export const SELECTED_TASK_KEY = "summrise.local.task";
/** The task the operator picked explicitly; a new active task does not steal that view. */
export const SELECTED_TASK_PIN_KEY = "summrise.local.task.pin";
/**
 * The hostless status cache (slice 4 §1.5), under its own key: a 2.2.0 host-shaped cache entry
 * must never be replayed as a hostless state, and the two shapes do not share a parser.
 */
export const CACHED_HOSTLESS_GROUP_KEY = "summrise.local.group.hostless";

/** The short machine key the fragment carries: first 12 characters, `this` for this machine. */
export function machineKey(id: string): string {
  return id.length > 12 ? id.slice(0, 12) : id;
}

/** The route's canonical hash. */
export function routeHash(route: LocalRoute): string {
  if (route.kind === "access") return ACCESS_HASH;
  return route.kind === "fleet"
    ? `#fleet/${route.page}`
    : `#machine/${route.machine}/${route.tab}`;
}

function isTab(value: string): value is LocalTab {
  return (LOCAL_TABS as readonly string[]).includes(value);
}

function isFleetPage(value: string): value is FleetPage {
  return (FLEET_PAGES as readonly string[]).includes(value);
}

function splitHash(hash: string): string {
  return hash.startsWith("#") ? hash.slice(1) : hash;
}

export type ResolvedHash = {
  /** False when the fragment names nothing the page knows: a caller leaves the screen alone. */
  known: boolean;
  /** The route to show, or null when the fragment names only a machine (no tab) / is empty. */
  route: LocalRoute | null;
  /** The canonical hash to settle the address on, or null when unknown. */
  canonical: string | null;
};

/**
 * Read a fragment against the current membership.
 *
 * Access is a local page setting and is never gated on group membership: `#access`, the old
 * `#fleet/access` address and the legacy `access` alias all resolve to it whether or not this
 * machine is joined. The remaining Fleet addresses while not joined are known legacy/bookmark
 * addresses, not invalid ones: they resolve to this machine's Terminal (Fleet is never mounted
 * when not joined). An unknown fragment is `known: false` so a scroll anchor such as `#updates`
 * does not pull the page off the surface it is showing.
 */
export function resolveHash(hash: string, { joined }: { joined: boolean }): ResolvedHash {
  const raw = splitHash(hash).trim();
  const fallback: ResolvedHash = {
    known: true,
    route: { kind: "machine", machine: "this", tab: "terminal" },
    canonical: DEFAULT_LOCAL_HASH
  };
  const access: ResolvedHash = {
    known: true,
    route: { kind: "access" },
    canonical: ACCESS_HASH
  };
  if (raw === "") return { known: false, route: null, canonical: null };

  // Access is a local page setting, not a Fleet page: always available, even when not joined.
  if (raw === "access") return access;

  // Canonical machine addressing: #machine/<machine>[/<tab>]
  if (raw === "machine" || raw.startsWith("machine/")) {
    const [, machine = "this", tab = "terminal"] = raw.split("/");
    if (machine === "") return { known: false, route: null, canonical: null };
    const nextTab: LocalTab = isTab(tab) ? tab : "terminal";
    const route: LocalRoute = { kind: "machine", machine, tab: nextTab };
    return { known: true, route, canonical: routeHash(route) };
  }

  // Canonical fleet addressing: #fleet/<page>
  if (raw.startsWith("fleet/")) {
    const page = raw.slice("fleet/".length);
    // The old Fleet Access address redirects to the always-available Access route.
    if (page === "access") return access;
    if (!isFleetPage(page)) return { known: false, route: null, canonical: null };
    if (!joined) return fallback;
    const route: LocalRoute = { kind: "fleet", page };
    return { known: true, route, canonical: routeHash(route) };
  }

  // Legacy addresses: named redirects, kept as bookmarks and as links inside reused tabs.
  const legacyDevice = /^device(?:\/([^/]+))?(?:\/.*)?$/.exec(raw);
  if (legacyDevice) {
    const tab = legacyDevice[1] ?? "terminal";
    // Retired device tabs keep answering: Overview was the machine's facts (now Machine), Memory
    // moved to Tools.
    const mapped: LocalTab = tab === "overview" ? "machine" : tab === "memory" ? "tools" : isTab(tab) ? tab : "terminal";
    const route: LocalRoute = { kind: "machine", machine: "this", tab: mapped };
    return { known: true, route, canonical: routeHash(route) };
  }
  if (raw === "home") {
    if (joined) return { known: true, route: { kind: "fleet", page: "overview" }, canonical: "#fleet/overview" };
    return fallback;
  }
  if (raw === "machines" || raw === "activity") {
    if (joined) {
      const route: LocalRoute = { kind: "fleet", page: raw };
      return { known: true, route, canonical: routeHash(route) };
    }
    return fallback;
  }
  if (raw === "capabilities" || raw === "plugins") {
    return { known: true, route: { kind: "machine", machine: "this", tab: "tools" }, canonical: "#machine/this/tools" };
  }
  return { known: false, route: null, canonical: null };
}

/**
 * The address a boot should show.
 *
 * A valid fragment wins and is settled on its canonical spelling. With no fragment, the remembered
 * route is restored when it still resolves under the current membership; otherwise the first-run
 * address (`#machine/this/terminal`) applies.
 */
export function bootHash(
  hash: string,
  { joined, remembered }: { joined: boolean; remembered: string | null }
): string {
  const direct = resolveHash(hash, { joined });
  if (direct.canonical !== null) return direct.canonical;
  // Only an empty fragment consults the remembered route: an unknown fragment is an in-page
  // anchor, not a route, and must not pull the boot to some other page.
  if (hash.replace(/^#/, "").trim() === "" && remembered !== null) {
    const restored = resolveHash(remembered, { joined });
    if (restored.canonical !== null) return restored.canonical;
  }
  return DEFAULT_LOCAL_HASH;
}

/** Read a localStorage value without letting a blocked store throw the page off its boot. */
function readStorage(key: string): string | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeStorage(key: string, value: string | null): void {
  try {
    if (typeof localStorage === "undefined") return;
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    /* a blocked store loses the preference, never the page */
  }
}

export function readOnboarded(): boolean {
  return readStorage(ONBOARDED_KEY) === "1";
}

export function writeOnboarded(onboarded: boolean): void {
  writeStorage(ONBOARDED_KEY, onboarded ? "1" : null);
}

export function readRememberedRoute(): string | null {
  return readStorage(REMEMBERED_ROUTE_KEY);
}

export function writeRememberedRoute(hash: string): void {
  writeStorage(REMEMBERED_ROUTE_KEY, hash);
}

/** Read the selected task id, or null when absent/corrupt (never throws off a blocked store). */
export function readSelectedTaskId(): string | null {
  const raw = readStorage(SELECTED_TASK_KEY);
  if (raw === null) return null;
  const id = raw.trim();
  if (id === "" || id.length > 128 || /[\u0000-\u001f\u007f]/.test(id)) return null;
  return id;
}

/** Persist the selected task id (`null` clears it). */
export function writeSelectedTaskId(id: string | null): void {
  const clean = id === null ? "" : id.trim();
  writeStorage(SELECTED_TASK_KEY, clean === "" || clean.length > 128 ? null : clean);
}

/** Read the explicitly pinned task id, or null when absent/corrupt. */
export function readSelectedTaskPin(): string | null {
  const raw = readStorage(SELECTED_TASK_PIN_KEY);
  if (raw === null) return null;
  const id = raw.trim();
  if (id === "" || id.length > 128 || /[\u0000-\u001f\u007f]/.test(id)) return null;
  return id;
}

/** Persist (or clear) the explicitly pinned task id. */
export function writeSelectedTaskPin(id: string | null): void {
  const clean = id === null ? "" : id.trim();
  writeStorage(SELECTED_TASK_PIN_KEY, clean === "" || clean.length > 128 ? null : clean);
}

export function readCachedGroup(): unknown | null {
  const raw = readStorage(CACHED_GROUP_KEY);
  if (raw === null) return null;
  try {
    return JSON.parse(raw) as unknown;
  } catch {
    return null;
  }
}

export function writeCachedGroup(value: unknown | null): void {
  writeStorage(CACHED_GROUP_KEY, value === null ? null : JSON.stringify(value));
}

/**
 * The last confirmed hostless status, or null.
 *
 * A cached entry is replayed only when it parses as a hostless status. A 2.2.0 host-shaped cache
 * entry (or a corrupted value) is ignored rather than half-read: the page boots from the live
 * read and never paints a host/peer fact the hostless contract retired.
 */
export function readCachedHostlessStatus(): HostlessStatus | null {
  const raw = readStorage(CACHED_HOSTLESS_GROUP_KEY);
  if (raw === null) return null;
  try {
    return parseHostlessStatus(JSON.parse(raw) as unknown);
  } catch {
    return null;
  }
}

export function writeCachedHostlessStatus(status: HostlessStatus | null): void {
  writeStorage(CACHED_HOSTLESS_GROUP_KEY, status === null ? null : JSON.stringify(status));
}
