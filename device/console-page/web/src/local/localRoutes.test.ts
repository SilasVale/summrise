import { beforeEach, describe, expect, it } from "vitest";
import {
  ACCESS_HASH,
  CACHED_HOSTLESS_GROUP_KEY,
  CACHED_GROUP_KEY,
  DEFAULT_LOCAL_HASH,
  FLEET_PAGES,
  FLEET_PAGE_LABELS,
  HOME_HASH,
  LOCAL_TABS,
  ONBOARDED_KEY,
  REMEMBERED_ROUTE_KEY,
  SELECTED_TASK_KEY,
  SELECTED_TASK_PIN_KEY,
  SETTINGS_HASH,
  SETTINGS_TABS,
  SETTINGS_TAB_LABELS,
  bootHash,
  machineKey,
  readCachedGroup,
  readCachedHostlessStatus,
  readOnboarded,
  readRememberedRoute,
  readSelectedTaskId,
  readSelectedTaskPin,
  resolveHash,
  routeHash,
  writeCachedGroup,
  writeSelectedTaskId,
  writeSelectedTaskPin,
  writeCachedHostlessStatus,
  writeOnboarded,
  writeRememberedRoute
} from "../localRoutes";

const notJoined = { joined: false };
const joined = { joined: true };

beforeEach(() => localStorage.clear());

describe("the local page's address table", () => {
  it("names the two destinations and the four settings tabs; legacy tables stay exported", () => {
    expect(SETTINGS_TABS).toEqual(["access", "update", "devices", "advanced"]);
    expect(Object.keys(SETTINGS_TAB_LABELS)).toEqual(["access", "update", "devices", "advanced"]);
    expect(SETTINGS_TAB_LABELS.devices).toBe("设备与群组");
    expect(HOME_HASH).toBe("#home");
    expect(SETTINGS_HASH).toBe("#settings/access");
    expect(DEFAULT_LOCAL_HASH).toBe("#home");
    expect(ACCESS_HASH).toBe("#settings/access");
    expect(LOCAL_TABS).toEqual(["terminal", "screen", "files", "runs", "tools", "machine"]);
    expect(FLEET_PAGES).toEqual(["overview", "machines", "activity"]);
    expect(FLEET_PAGE_LABELS.machines).toBe("Machines");
  });

  it("resolves the canonical workbench and settings tabs, with 设置 defaulting to AI 接入", () => {
    expect(resolveHash("#home", notJoined)).toEqual({ known: true, route: { kind: "home" }, canonical: "#home" });
    expect(resolveHash("#home", joined)).toEqual({ known: true, route: { kind: "home" }, canonical: "#home" });
    expect(resolveHash("#settings", joined)).toEqual({
      known: true,
      route: { kind: "settings", tab: "access" },
      canonical: "#settings/access"
    });
    for (const tab of SETTINGS_TABS) {
      expect(resolveHash(`#settings/${tab}`, notJoined)).toEqual({
        known: true,
        route: { kind: "settings", tab },
        canonical: `#settings/${tab}`
      });
      expect(resolveHash(`#settings/${tab}`, joined)).toEqual({
        known: true,
        route: { kind: "settings", tab },
        canonical: `#settings/${tab}`
      });
    }
  });

  it("resolves the operation-records page and one record, encoding the id in the address", () => {
    for (const membership of [joined, notJoined]) {
      expect(resolveHash("#records", membership)).toEqual({
        known: true,
        route: { kind: "records", id: null },
        canonical: "#records"
      });
    }
    expect(resolveHash("#records/rec-abc", joined)).toEqual({
      known: true,
      route: { kind: "records", id: "rec-abc" },
      canonical: "#records/rec-abc"
    });
    expect(resolveHash("#records/rec%20a%2Fb", joined)).toEqual({
      known: true,
      route: { kind: "records", id: "rec a/b" },
      canonical: "#records/rec%20a%2Fb"
    });
    // A record id is one path segment: empty, unencoded slashes, malformed escapes and overlong ids
    // are not records addresses (they stay unknown, so the page does not move).
    for (const hash of ["#records/", "#records/a/b", "#records/%E0%A4%A", "#records/%20", `#records/${"x".repeat(129)}`]) {
      expect(resolveHash(hash, joined), hash).toEqual({ known: false, route: null, canonical: null });
    }
    expect(routeHash({ kind: "records", id: null })).toBe("#records");
    expect(routeHash({ kind: "records", id: "rec a/b" })).toBe("#records/rec%20a%2Fb");
  });

  it("redirects #access / #fleet/access to AI 接入 whether or not joined", () => {
    for (const membership of [joined, notJoined]) {
      for (const hash of ["#access", "access", "#fleet/access", "#device/access"]) {
        if (hash === "#device/access") continue;
        expect(resolveHash(hash, membership), hash).toEqual({
          known: true,
          route: { kind: "settings", tab: "access" },
          canonical: "#settings/access"
        });
      }
    }
  });

  it("redirects the old Fleet pages to 设备与群组, keeping the requested group sub-page while joined", () => {
    for (const page of FLEET_PAGES) {
      expect(resolveHash(`#fleet/${page}`, joined)).toEqual({
        known: true,
        route: { kind: "settings", tab: "devices", group: page },
        canonical: "#settings/devices"
      });
      expect(resolveHash(`#fleet/${page}`, notJoined)).toEqual({
        known: true,
        route: { kind: "settings", tab: "devices" },
        canonical: "#settings/devices"
      });
    }
    expect(resolveHash("#fleet/nope", joined)).toEqual({ known: false, route: null, canonical: null });
    expect(resolveHash("#fleet/access/extra", joined)).toEqual({ known: false, route: null, canonical: null });
  });

  it("redirects the old per-machine pages and legacy aliases to the appropriate destination", () => {
    // tools / capabilities / plugins / device memory were 本机 tools: now 高级.
    for (const hash of ["#machine/this/tools", "#machine/abcdef123456/tools", "#capabilities", "#plugins", "#device/memory"]) {
      expect(resolveHash(hash, notJoined).canonical, hash).toBe("#settings/advanced");
    }
    expect(resolveHash("#machine/this/machine", notJoined).canonical).toBe("#settings/devices");
    expect(resolveHash("#device", notJoined).canonical).toBe("#home");
    expect(resolveHash("#device/overview", notJoined).canonical).toBe("#settings/devices");
    expect(resolveHash("#device/files", notJoined).canonical).toBe("#home");
    expect(resolveHash("#device/nonsense", notJoined).canonical).toBe("#home");
    // Retired local tool tabs land on the workbench (their tools live in 展开实时画面 now).
    for (const hash of ["#machine/this/terminal", "#machine/this/files", "#machine/this/runs", "#machine/this/screen", "#machine/this"]) {
      expect(resolveHash(hash, notJoined), hash).toEqual({ known: true, route: { kind: "home" }, canonical: "#home" });
    }
    expect(resolveHash("#machine/abcdef123456/files", notJoined).canonical).toBe("#home");
    // Old device/fleet names: machines/activity land on the group pages.
    for (const legacy of ["machines", "activity"]) {
      expect(resolveHash(`#${legacy}`, joined)).toEqual({
        known: true,
        route: { kind: "settings", tab: "devices", group: legacy },
        canonical: "#settings/devices"
      });
      expect(resolveHash(`#${legacy}`, notJoined).canonical).toBe("#settings/devices");
    }
  });

  it("treats an unknown fragment as unknown so a scroll anchor does not move the page", () => {
    for (const hash of ["#signin", "#updates", "#fleet", "#fleet/", "#machine/", "#access/extra", "#settings/nope", "#settings/"]) {
      expect(resolveHash(hash, joined), `${hash} joined`).toEqual({ known: false, route: null, canonical: null });
      expect(resolveHash(hash, notJoined), `${hash} not joined`).toEqual({ known: false, route: null, canonical: null });
    }
    expect(resolveHash("", joined)).toEqual({ known: false, route: null, canonical: null });
    expect(resolveHash("", notJoined)).toEqual({ known: false, route: null, canonical: null });
  });

  it("round-trips routes through routeHash", () => {
    expect(routeHash({ kind: "home" })).toBe("#home");
    expect(routeHash({ kind: "records", id: null })).toBe("#records");
    expect(routeHash({ kind: "records", id: "rec-1" })).toBe("#records/rec-1");
    for (const tab of SETTINGS_TABS) {
      expect(routeHash({ kind: "settings", tab })).toBe(`#settings/${tab}`);
    }
    expect(machineKey("0123456789abcdef")).toBe("0123456789ab");
    expect(machineKey("short")).toBe("short");
  });
});

describe("the hostless status cache", () => {
  const hostless = {
    joined: true,
    removed: false,
    group: { id: "grp-hostless", name: "home" },
    role: "admin",
    this_device_id: "1111111111111111111111111111111111111111111111111111111111111111",
    sync: { state: "fresh", reachable_peers: 1, total_peers: 1 }
  };
  const hostShaped = {
    joined: true,
    reachable: true,
    host_peer_id: "9f2c4e7a1b6d8f0a3c5e7b9d1f2a4c6e8b0d2f4a6c8e0b2d4f6a8c0e2b4d6f8a",
    group: { id: "grp-home", name: "home", host: "9f2c4e7a1b6d8f0a3c5e7b9d1f2a4c6e8b0d2f4a6c8e0b2d4f6a8c0e2b4d6f8a" }
  };

  it("round-trips a hostless status under its own key", () => {
    expect(readCachedHostlessStatus()).toBeNull();
    writeCachedHostlessStatus(hostless as never);
    expect(localStorage.getItem(CACHED_HOSTLESS_GROUP_KEY)).not.toBeNull();
    const read = readCachedHostlessStatus();
    expect(read?.hostless).toBe(true);
    expect(read?.group?.name).toBe("home");
    expect(read?.sync.state).toBe("fresh");
    writeCachedHostlessStatus(null);
    expect(localStorage.getItem(CACHED_HOSTLESS_GROUP_KEY)).toBeNull();
  });

  it("ignores a host-shaped entry in either cache key and a corrupt value", () => {
    writeCachedGroup(hostShaped);
    expect(readCachedHostlessStatus()).toBeNull();
    localStorage.setItem(CACHED_HOSTLESS_GROUP_KEY, JSON.stringify(hostShaped));
    expect(readCachedHostlessStatus()).toBeNull();
    localStorage.setItem(CACHED_HOSTLESS_GROUP_KEY, "{not json");
    expect(readCachedHostlessStatus()).toBeNull();
  });
});

describe("bootHash and the remembered route", () => {
  it("lets a valid fragment win and settles it on its canonical spelling", () => {
    expect(bootHash("#device/files", { joined: false, remembered: "#settings/update" })).toBe("#home");
    expect(bootHash("#machine/this/tools", { joined: true, remembered: "#access" })).toBe("#settings/advanced");
    expect(bootHash("#access", { joined: true, remembered: null })).toBe("#settings/access");
    expect(bootHash("#access", { joined: false, remembered: null })).toBe("#settings/access");
    expect(bootHash("#fleet/access", { joined: true, remembered: null })).toBe("#settings/access");
    expect(bootHash("#fleet/access", { joined: false, remembered: null })).toBe("#settings/access");
    expect(bootHash("#fleet/machines", { joined: true, remembered: null })).toBe("#settings/devices");
    // A remaining Fleet bookmark while not joined still answers its settings tab.
    expect(bootHash("#fleet/machines", { joined: false, remembered: "#settings/access" })).toBe("#settings/devices");
    expect(bootHash("#settings/devices", { joined: false, remembered: null })).toBe("#settings/devices");
  });

  it("restores the remembered route with no fragment when it still resolves", () => {
    expect(bootHash("", { joined: true, remembered: "#settings/devices" })).toBe("#settings/devices");
    expect(bootHash("", { joined: false, remembered: "#home" })).toBe("#home");
    // A remembered settings tab restores even when not joined, under either spelling.
    for (const remembered of ["#access", "#fleet/access", "access"]) {
      expect(bootHash("", { joined: true, remembered }), remembered).toBe("#settings/access");
      expect(bootHash("", { joined: false, remembered }), remembered).toBe("#settings/access");
    }
    for (const remembered of ["#machine/this/tools", "#capabilities", "#plugins"]) {
      expect(bootHash("", { joined: true, remembered }), remembered).toBe("#settings/advanced");
    }
    // A remembered unknown value falls to the workbench.
    expect(bootHash("", { joined: true, remembered: "#signin" })).toBe("#home");
    expect(bootHash("", { joined: false, remembered: "#signin" })).toBe("#home");
    expect(bootHash("", { joined: false, remembered: null })).toBe("#home");
  });

  it("does not let a remembered route override an unknown fragment", () => {
    // An unknown fragment is a scroll anchor, not a route: the page keeps its current view and
    // the boot does not yank it to the remembered route.
    expect(bootHash("#updates", { joined: true, remembered: "#settings/devices" })).toBe("#home");
    expect(bootHash("#updates", { joined: false, remembered: "#access" })).toBe("#home");
    expect(bootHash("#class", { joined: true, remembered: "#settings/devices" })).toBe("#home");
  });

  it("remembers the onboarding flag, the route and the cached group, tolerating a corrupt cache", () => {
    expect(readOnboarded()).toBe(false);
    writeOnboarded(true);
    expect(localStorage.getItem(ONBOARDED_KEY)).toBe("1");
    expect(readOnboarded()).toBe(true);
    writeOnboarded(false);
    expect(localStorage.getItem(ONBOARDED_KEY)).toBeNull();

    expect(readRememberedRoute()).toBeNull();
    writeRememberedRoute("#machine/this/files");
    expect(localStorage.getItem(REMEMBERED_ROUTE_KEY)).toBe("#machine/this/files");
    expect(readRememberedRoute()).toBe("#machine/this/files");

    expect(readCachedGroup()).toBeNull();
    writeCachedGroup({ name: "home", role: "admin" });
    expect(JSON.parse(localStorage.getItem(CACHED_GROUP_KEY)!)).toEqual({ name: "home", role: "admin" });
    expect(readCachedGroup()).toEqual({ name: "home", role: "admin" });
    writeCachedGroup(null);
    expect(localStorage.getItem(CACHED_GROUP_KEY)).toBeNull();
    localStorage.setItem(CACHED_GROUP_KEY, "{not json");
    expect(readCachedGroup()).toBeNull();
  });

  it("persists the selected AI task id as page state, rejecting corrupt values", () => {
    expect(SELECTED_TASK_KEY).toBe("summrise.local.task");
    expect(readSelectedTaskId()).toBeNull();
    writeSelectedTaskId("task-0123456789abcdef-abcdef-1");
    expect(localStorage.getItem(SELECTED_TASK_KEY)).toBe("task-0123456789abcdef-abcdef-1");
    expect(readSelectedTaskId()).toBe("task-0123456789abcdef-abcdef-1");
    writeSelectedTaskId(null);
    expect(localStorage.getItem(SELECTED_TASK_KEY)).toBeNull();
    expect(readSelectedTaskId()).toBeNull();
    // Corrupt/control/oversized values are ignored rather than replayed as a task id.
    localStorage.setItem(SELECTED_TASK_KEY, "  ");
    expect(readSelectedTaskId()).toBeNull();
    localStorage.setItem(SELECTED_TASK_KEY, "bad\u0007id");
    expect(readSelectedTaskId()).toBeNull();
    localStorage.setItem(SELECTED_TASK_KEY, "x".repeat(129));
    expect(readSelectedTaskId()).toBeNull();
    writeSelectedTaskId("  task-1  ");
    expect(readSelectedTaskId()).toBe("task-1");
    // The explicit-pick pin is a separate bounded page-state key.
    expect(SELECTED_TASK_PIN_KEY).toBe("summrise.local.task.pin");
    expect(readSelectedTaskPin()).toBeNull();
    writeSelectedTaskPin("task-1");
    expect(localStorage.getItem(SELECTED_TASK_PIN_KEY)).toBe("task-1");
    expect(readSelectedTaskPin()).toBe("task-1");
    writeSelectedTaskPin(null);
    expect(localStorage.getItem(SELECTED_TASK_PIN_KEY)).toBeNull();
    localStorage.setItem(SELECTED_TASK_PIN_KEY, "bad\u0007id");
    expect(readSelectedTaskPin()).toBeNull();
  });
});
