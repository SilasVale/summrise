import { beforeEach, describe, expect, it } from "vitest";
import {
  CACHED_HOSTLESS_GROUP_KEY,
  CACHED_GROUP_KEY,
  DEFAULT_LOCAL_HASH,
  FLEET_PAGES,
  LOCAL_TABS,
  ONBOARDED_KEY,
  REMEMBERED_ROUTE_KEY,
  SELECTED_TASK_KEY,
  SELECTED_TASK_PIN_KEY,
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
  it("names the six Machine tabs and the four Fleet pages", () => {
    expect(LOCAL_TABS).toEqual(["terminal", "screen", "files", "runs", "tools", "machine"]);
    expect(FLEET_PAGES).toEqual(["overview", "machines", "activity", "access"]);
    expect(DEFAULT_LOCAL_HASH).toBe("#machine/this/terminal");
  });

  it("resolves canonical machine routes and settles bad tabs on Terminal", () => {
    expect(resolveHash("#machine/this/files", notJoined)).toEqual({
      known: true,
      route: { kind: "machine", machine: "this", tab: "files" },
      canonical: "#machine/this/files"
    });
    expect(resolveHash("#machine/abcdef123456/tools", notJoined)).toEqual({
      known: true,
      route: { kind: "machine", machine: "abcdef123456", tab: "tools" },
      canonical: "#machine/abcdef123456/tools"
    });
    expect(resolveHash("#machine/this", notJoined)).toEqual({
      known: true,
      route: { kind: "machine", machine: "this", tab: "terminal" },
      canonical: "#machine/this/terminal"
    });
    expect(resolveHash("#machine/this/overview", notJoined)).toEqual({
      known: true,
      route: { kind: "machine", machine: "this", tab: "terminal" },
      canonical: "#machine/this/terminal"
    });
  });

  it("keeps Fleet reachable only while joined and lands a Fleet bookmark on Terminal otherwise", () => {
    expect(resolveHash("#fleet/machines", joined)).toEqual({
      known: true,
      route: { kind: "fleet", page: "machines" },
      canonical: "#fleet/machines"
    });
    expect(resolveHash("#fleet/machines", notJoined)).toEqual({
      known: true,
      route: { kind: "machine", machine: "this", tab: "terminal" },
      canonical: "#machine/this/terminal"
    });
    expect(resolveHash("#fleet/nope", joined)).toEqual({ known: false, route: null, canonical: null });
  });

  it("redirects the legacy hub and device addresses by name", () => {
    expect(resolveHash("#device", notJoined).canonical).toBe("#machine/this/terminal");
    expect(resolveHash("#device/files", notJoined).route).toEqual({ kind: "machine", machine: "this", tab: "files" });
    expect(resolveHash("#device/overview", notJoined).route).toEqual({ kind: "machine", machine: "this", tab: "machine" });
    expect(resolveHash("#device/memory", notJoined).route).toEqual({ kind: "machine", machine: "this", tab: "tools" });
    expect(resolveHash("#device/tools/plugins", notJoined).route).toEqual({ kind: "machine", machine: "this", tab: "tools" });
    expect(resolveHash("#device/nonsense", notJoined).route).toEqual({ kind: "machine", machine: "this", tab: "terminal" });
    expect(resolveHash("#capabilities", notJoined).canonical).toBe("#machine/this/tools");
    expect(resolveHash("#plugins", notJoined).canonical).toBe("#machine/this/tools");
    // Home/Machines/Activity/Access are Fleet names only: joined redirects, local-only falls back.
    for (const legacy of ["home", "machines", "activity", "access"]) {
      const expected = legacy === "home" ? "#fleet/overview" : `#fleet/${legacy}`;
      expect(resolveHash(`#${legacy}`, joined).canonical, legacy).toBe(expected);
      expect(resolveHash(`#${legacy}`, notJoined).canonical, legacy).toBe("#machine/this/terminal");
    }
  });

  it("treats an unknown fragment as unknown so a scroll anchor does not move the page", () => {
    for (const hash of ["#signin", "#updates", "#fleet", "#fleet/", "#machine/"]) {
      expect(resolveHash(hash, joined), hash).toEqual({ known: false, route: null, canonical: null });
    }
    expect(resolveHash("", joined)).toEqual({ known: false, route: null, canonical: null });
  });

  it("round-trips routes through routeHash", () => {
    expect(routeHash({ kind: "fleet", page: "access" })).toBe("#fleet/access");
    expect(routeHash({ kind: "machine", machine: "abc", tab: "runs" })).toBe("#machine/abc/runs");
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
    expect(bootHash("#device/files", { joined: false, remembered: "#machine/this/tools" })).toBe(
      "#machine/this/files"
    );
    expect(bootHash("#fleet/access", { joined: true, remembered: null })).toBe("#fleet/access");
    // A Fleet bookmark while not joined is a known address: it settles on the local fallback.
    expect(bootHash("#fleet/access", { joined: false, remembered: "#fleet/machines" })).toBe(
      "#machine/this/terminal"
    );
  });

  it("restores the remembered route with no fragment when it still resolves", () => {
    expect(bootHash("", { joined: true, remembered: "#fleet/machines" })).toBe("#fleet/machines");
    expect(bootHash("", { joined: false, remembered: "#machine/this/runs" })).toBe("#machine/this/runs");
    // A remembered Fleet route loses its claim when the machine is no longer in a group.
    expect(bootHash("", { joined: false, remembered: "#fleet/machines" })).toBe("#machine/this/terminal");
    // A remembered unknown value falls to the first-run address.
    expect(bootHash("", { joined: true, remembered: "#signin" })).toBe("#machine/this/terminal");
    expect(bootHash("", { joined: false, remembered: null })).toBe("#machine/this/terminal");
  });

  it("does not let a remembered route override an unknown fragment", () => {
    // An unknown fragment is a scroll anchor, not a route: the page keeps its current view and
    // the boot does not yank it to the remembered route.
    expect(bootHash("#updates", { joined: true, remembered: "#fleet/machines" })).toBe("#machine/this/terminal");
    expect(bootHash("#class", { joined: true, remembered: "#fleet/machines" })).toBe("#machine/this/terminal");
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
