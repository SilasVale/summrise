/**
 * The local-first page's address table (design 2026-12-27: one task, one thread).
 *
 * One local origin, one hash tree:
 *   #home                       the workbench (recent tasks + one task thread)
 *   #records                    operation records (this machine's reusable procedures)
 *   #records/<id>               one operation record
 *   #settings/access            AI 接入: DSH connect, invite, manual MCP
 *   #settings/update            update & rollback
 *   #settings/devices           devices & groups (local machine facts + group pages)
 *   #settings/advanced          tools, plugins, memory, processes, tokens, activity, logs
 *
 * Old addresses keep working as named redirects: `#access` / `#fleet/access` land on the AI 接入
 * settings tab, `#fleet/<page>` and `#machine/.../machine` on 设备与群组, `#machine/.../tools` and
 * `#capabilities` / `#plugins` / `#device/memory` on 高级, and the retired local tool tabs
 * (`terminal`, `screen`, `files`, `runs`) on the workbench. Unknown fragments are not routes
 * (in-page anchors such as `#updates` must not move the page).
 *
 * This module is pure (localStorage is the only side effect, behind guards and try/catch) so the
 * route table and the remembered-route rule are testable without rendering the page.
 */

import { parseHostlessStatus, type HostlessStatus } from "./local/localGroupModel";

/** Legacy local tabs kept as named redirects; the new shell has no per-tool page routes. */
export type LocalTab = "terminal" | "screen" | "files" | "runs" | "tools" | "machine";
export type FleetPage = "overview" | "machines" | "activity";
export type SettingsTab = "access" | "update" | "devices" | "advanced";

export const LOCAL_TABS: readonly LocalTab[] = ["terminal", "screen", "files", "runs", "tools", "machine"];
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
export const SETTINGS_TABS: readonly SettingsTab[] = ["access", "update", "devices", "advanced"];
export const SETTINGS_TAB_LABELS: Record<SettingsTab, string> = {
  access: "AI 接入",
  update: "更新",
  devices: "设备与群组",
  advanced: "高级"
};

export type LocalRoute =
  | { kind: "home" }
  | { kind: "records"; id: string | null }
  | { kind: "settings"; tab: SettingsTab; group?: FleetPage };

export const HOME_HASH = "#home";
export const SETTINGS_HASH = "#settings/access";
/** The first-run landing and the fallback for every unknown or not-joined Fleet address. */
export const DEFAULT_LOCAL_HASH = HOME_HASH;
/** The old Access address still answers, now as a settings tab redirect. */
export const ACCESS_HASH = "#settings/access";

export const ONBOARDED_KEY = "summrise.local.onboarded";
export const REMEMBERED_ROUTE_KEY = "summrise.local.route";
export const CACHED_GROUP_KEY = "summrise.local.group";
/**
 * The selected AI task id (page state, not an address): `null` (key absent) means no task is
 * selected; the page falls back to the newest running/handed-over task on boot. No task deep
 * link — the address still records a position only.
 */
export const SELECTED_TASK_KEY = "summrise.local.task";
/** The task the operator picked explicitly; a new active task does not steal that view. */
export const SELECTED_TASK_PIN_KEY = "summrise.local.task.pin";
/**
 * The hostless status cache, under its own key: a 2.2.0 host-shaped cache entry must never be
 * replayed as a hostless state, and the two shapes do not share a parser.
 */
export const CACHED_HOSTLESS_GROUP_KEY = "summrise.local.group.hostless";

/** The short machine key the fragment carries: first 12 characters, `this` for this machine. */
export function machineKey(id: string): string {
  return id.length > 12 ? id.slice(0, 12) : id;
}

/** The route's canonical hash. */
export function routeHash(route: LocalRoute): string {
  if (route.kind === "home") return HOME_HASH;
  if (route.kind === "records") {
    return route.id === null || route.id === "" ? "#records" : `#records/${encodeURIComponent(route.id)}`;
  }
  return `#settings/${route.tab}`;
}

function isSettingsTab(value: string): value is SettingsTab {
  return (SETTINGS_TABS as readonly string[]).includes(value);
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
  /** The route to show, or null when the fragment names nothing routable / is empty. */
  route: LocalRoute | null;
  /** The canonical hash to settle the address on, or null when unknown. */
  canonical: string | null;
};

const HOME: ResolvedHash = { known: true, route: { kind: "home" }, canonical: HOME_HASH };

function settings(tab: SettingsTab, group?: FleetPage): ResolvedHash {
  const route: LocalRoute = group === undefined ? { kind: "settings", tab } : { kind: "settings", tab, group };
  return { known: true, route, canonical: `#settings/${tab}` };
}

const UNKNOWN: ResolvedHash = { known: false, route: null, canonical: null };

/**
 * Read a fragment against the current membership.
 *
 * The AI 接入 / 更新 / 高级 tabs are local page settings and are never gated on group
 * membership. The group sub-pages (`#fleet/<page>`) redirect to 设备与群组 while joined; while not
 * joined they redirect to the same settings tab, where the join/create entry lives. Unknown
 * fragments are `known: false` so a scroll anchor such as `#updates` does not move the page.
 */
export function resolveHash(hash: string, { joined }: { joined: boolean }): ResolvedHash {
  const raw = splitHash(hash).trim();
  if (raw === "") return UNKNOWN;

  // Canonical addresses.
  if (raw === "home") return HOME;
  if (raw === "records") return { known: true, route: { kind: "records", id: null }, canonical: "#records" };
  if (raw.startsWith("records/")) {
    const rest = raw.slice("records/".length);
    if (rest === "" || rest.includes("/") || rest.length > 256) return UNKNOWN;
    let decoded: string;
    try {
      decoded = decodeURIComponent(rest);
    } catch {
      return UNKNOWN;
    }
    const id = decoded.trim();
    if (id === "" || id.length > 128) return UNKNOWN;
    return { known: true, route: { kind: "records", id }, canonical: `#records/${encodeURIComponent(id)}` };
  }
  if (raw === "settings") return settings("access");
  if (raw.startsWith("settings/")) {
    const rest = raw.slice("settings/".length);
    if (isSettingsTab(rest)) return settings(rest);
    return UNKNOWN;
  }

  // Old AI 接入 and Fleet Access addresses: always available, joined or not.
  if (raw === "access") return settings("access");
  if (raw === "fleet/access") return settings("access");

  // Canonical group sub-pages (old Fleet): devices & groups, joined or not.
  if (raw.startsWith("fleet/")) {
    const page = raw.slice("fleet/".length);
    if (!isFleetPage(page)) return UNKNOWN;
    return settings("devices", joined ? page : undefined);
  }

  // Old per-machine pages: tools/machine were 本机 pages, the rest retired local tool tabs.
  if (raw === "machine" || raw.startsWith("machine/")) {
    const [, machine = "this", tab = "terminal"] = raw.split("/");
    if (machine === "") return UNKNOWN;
    if (tab === "tools") return settings("advanced");
    if (tab === "machine") return settings("devices");
    return HOME;
  }

  // Older legacy hub/device aliases, kept as named redirects.
  const legacyDevice = /^device(?:\/([^/]+))?(?:\/.*)?$/.exec(raw);
  if (legacyDevice) {
    const tab = legacyDevice[1] ?? "terminal";
    if (tab === "tools" || tab === "memory") return settings("advanced");
    if (tab === "machine" || tab === "overview") return settings("devices");
    return HOME;
  }
  if (raw === "capabilities" || raw === "plugins") return settings("advanced");
  if (raw === "machines" || raw === "activity") return settings("devices", joined ? raw : undefined);

  return UNKNOWN;
}

/**
 * The address a boot should show.
 *
 * A valid fragment wins and is settled on its canonical spelling. With no fragment, the remembered
 * route is restored when it still resolves; otherwise the workbench (`#home`) applies.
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
