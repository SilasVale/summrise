import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  deviceLocalPanelToken,
  fetchBootstrapPanelToken,
  isDeviceLocalEntry,
  isDeviceLocalPath,
  probeLocalFirstSession,
  resetDeviceLocalBootstrapForTest,
} from "./deviceLocal";

function answer(ok: boolean, body: unknown): Response {
  return {
    ok,
    status: ok ? 200 : 403,
    json: async () => body,
  } as Response;
}

/** The device's bootstrap answer: a ticket, then this boot's panel token. */
function deviceFetch() {
  return vi.fn(async (input: string) =>
    input === "/api/panel/bootstrap"
      ? answer(true, { ticket: "t-1", expires_at_ms: 1, local: true })
      : answer(true, { panel_token: "panel-secret", local: true }),
  );
}

beforeEach(() => {
  resetDeviceLocalBootstrapForTest();
});

describe("isDeviceLocalEntry", () => {
  it("names the two entries the device serves: the canonical root and the transition alias", () => {
    expect(isDeviceLocalEntry("/")).toBe(true);
    expect(isDeviceLocalEntry("/console-app")).toBe(true);
    expect(isDeviceLocalEntry("/console-app/")).toBe(true);
    expect(isDeviceLocalEntry("/console-app/app")).toBe(true);
  });

  it("does not name console-only paths or lookalikes", () => {
    expect(isDeviceLocalEntry("/app")).toBe(false);
    expect(isDeviceLocalEntry("/console-appliance")).toBe(false);
    expect(isDeviceLocalEntry("/machines/console-app")).toBe(false);
  });
});

describe("isDeviceLocalPath", () => {
  it("keeps the legacy mount device-local before the asynchronous bootstrap lands", () => {
    expect(isDeviceLocalPath("/console-app")).toBe(true);
    expect(isDeviceLocalPath("/console-app/")).toBe(true);
    expect(isDeviceLocalPath("/console-app/app")).toBe(true);
  });

  it("treats the token's presence as the signal on the canonical root", async () => {
    // The root is the console's address too, so the path alone claims nothing...
    expect(isDeviceLocalPath("/")).toBe(false);
    await expect(fetchBootstrapPanelToken("/", deviceFetch())).resolves.toBe("panel-secret");
    // ...and the answer is what makes it the device's own surface.
    expect(isDeviceLocalPath("/")).toBe(true);
  });

  it("never claims a non-local URL when the bootstrap is refused", async () => {
    const fetchFn = vi.fn(async () => answer(false, { error: "loopback_only" }));
    await expect(fetchBootstrapPanelToken("/", fetchFn)).resolves.toBeNull();
    for (const pathname of ["/", "/app", "/console-appliance", "/machines/console-app"]) {
      expect(isDeviceLocalPath(pathname)).toBe(false);
    }
    // The legacy mount stays the one address that is device-local by itself.
    expect(isDeviceLocalPath("/console-app")).toBe(true);
  });

  it("forgets the token on reset, so the root claim goes with it", async () => {
    await fetchBootstrapPanelToken("/console-app", deviceFetch());
    expect(isDeviceLocalPath("/")).toBe(true);
    resetDeviceLocalBootstrapForTest();
    expect(isDeviceLocalPath("/")).toBe(false);
  });
});

describe("fetchBootstrapPanelToken", () => {
  it("mints then redeems once and caches in memory", async () => {
    const fetchFn = deviceFetch();
    await expect(fetchBootstrapPanelToken("/console-app", fetchFn)).resolves.toBe("panel-secret");
    await expect(fetchBootstrapPanelToken("/console-app", fetchFn)).resolves.toBe("panel-secret");
    expect(fetchFn).toHaveBeenCalledTimes(2);
  });

  it("bootstraps from the canonical root as well as the alias", async () => {
    // Two entries, one device answer: the root is where S3 put the page.
    const fetchFn = deviceFetch();
    await expect(fetchBootstrapPanelToken("/", fetchFn)).resolves.toBe("panel-secret");
    expect(fetchFn).toHaveBeenCalledTimes(2);
  });

  it("concurrent boot calls share one mint and the getter exposes the token", async () => {
    const fetchFn = deviceFetch();
    const [a, b] = await Promise.all([
      fetchBootstrapPanelToken("/console-app", fetchFn),
      fetchBootstrapPanelToken("/console-app", fetchFn),
    ]);
    expect(a).toBe("panel-secret");
    expect(b).toBe("panel-secret");
    expect(fetchFn).toHaveBeenCalledTimes(2);
    expect(deviceLocalPanelToken()).toBe("panel-secret");
  });

  it("never asks outside a device-local entry", async () => {
    const fetchFn = vi.fn(async () => answer(true, {}));
    for (const pathname of ["/app", "/machines/console-app", "/console-appliance"]) {
      await expect(fetchBootstrapPanelToken(pathname, fetchFn)).resolves.toBeNull();
    }
    expect(fetchFn).not.toHaveBeenCalled();
  });

  it("returns null when minting is refused", async () => {
    const fetchFn = vi.fn(async () => answer(false, { error: "loopback_only" }));
    await expect(fetchBootstrapPanelToken("/console-app", fetchFn)).resolves.toBeNull();
  });

  it("returns null on a malformed mint answer", async () => {
    const fetchFn = vi.fn(async () => answer(true, { ticket: 42, local: true }));
    await expect(fetchBootstrapPanelToken("/console-app", fetchFn)).resolves.toBeNull();
  });

  it("returns null when redeeming is refused", async () => {
    const fetchFn = vi.fn(async (input: string) =>
      input === "/api/panel/bootstrap"
        ? answer(true, { ticket: "t-1", expires_at_ms: 1, local: true })
        : answer(false, { error: "bootstrap_refused" }),
    );
    await expect(fetchBootstrapPanelToken("/console-app", fetchFn)).resolves.toBeNull();
  });
});

describe("probeLocalFirstSession", () => {
  it("reads the local-first scope from /session alone", async () => {
    const fetchFn = vi.fn(async (input: string) =>
      input === "/session"
        ? answer(true, { authenticated: true, via: "local", scope: "local", name: "workshop", version: "2.2.0" })
        : answer(false, {}),
    );
    await expect(probeLocalFirstSession(fetchFn)).resolves.toMatchObject({ scope: "local", name: "workshop" });
    expect(fetchFn).toHaveBeenCalledTimes(1);
    expect(fetchFn).toHaveBeenCalledWith("/session", { headers: { accept: "application/json" } });
  });

  it("answers null for a hub answer, a refusal, a malformed body and a failed fetch", async () => {
    await expect(probeLocalFirstSession(async () => answer(true, { authenticated: false }))).resolves.toBeNull();
    await expect(probeLocalFirstSession(async () => answer(true, { scope: "hub" }))).resolves.toBeNull();
    await expect(probeLocalFirstSession(async () => answer(false, { scope: "local" }))).resolves.toBeNull();
    await expect(
      probeLocalFirstSession(async () => ({ ...answer(true, {}), json: async () => null }) as Response),
    ).resolves.toBeNull();
    await expect(
      probeLocalFirstSession(async () => {
        throw new TypeError("offline");
      }),
    ).resolves.toBeNull();
  });
});
