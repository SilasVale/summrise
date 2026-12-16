// THE FIRST-LOAD PROBE ORDER (hub:principal:order). On a fresh hub-entry sign-in a child's first
// `/mcp` (the monitor chip's `monitor.list`) can fire while `/fleet`, `/tokens` and `/audit` are
// still in flight. App's probe used to wait for those hub reads before starting `/health`, so
// `principalFetch` saw the assertion capability unknown with no probe in flight and sent that
// first `/mcp` credential-less: a 401, then mint + retry, which the real hub gate records.
//
// App, api, callTool, the principal holder and the HTTP boundary are all real here; only the
// network is mocked (and xterm's optional canvas probe, which jsdom lacks).
import { act, render, waitFor } from "@testing-library/react";
import { afterAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "./App";
import { resetPrincipalCapabilityForTest, type Device } from "./api";
import { forgetPrincipal, PRINCIPAL_CREDENTIAL_HEADER } from "./principal";
import { resetFleetRecord } from "./useFleetRecord";
import { resetJoinMarks } from "./useJoinMarks";
import { resetMachineDays } from "./useMachineDay";
import { resetMachineRows } from "./useMachineRows";
import { resetToolCatalogueCache } from "./useToolCatalogue";

// Xterm probes optional canvas while importing the real hidden workspace. jsdom has no canvas.
const canvasContext = vi.hoisted(() => {
  const descriptor = Object.getOwnPropertyDescriptor(HTMLCanvasElement.prototype, "getContext")!;
  Object.defineProperty(HTMLCanvasElement.prototype, "getContext", { configurable: true, value: () => null });
  return descriptor;
});
afterAll(() => Object.defineProperty(HTMLCanvasElement.prototype, "getContext", canvasContext));

const MACHINE: Device = { id: "order-device", name: "hub", online: true, version: "0.3.42", last_seen_ms: 1 };

function json(value: unknown, status = 200) {
  return new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" }
  });
}

function tool(value: unknown) {
  return json({ result: { content: [{ type: "text", text: JSON.stringify(value) }] } });
}

function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

/// The mint answer for the holder the request named: enough for `acceptAssertion` to keep it.
function assertionFor(holder: string) {
  const expiresAtMs = Date.now() + 10 * 60 * 1000;
  return {
    assertion: {
      v: 1,
      workspace: "11".repeat(16),
      principal: "00".repeat(16),
      role: "operator",
      grant_epoch: 1,
      issued_at_ms: expiresAtMs - 15 * 60 * 1000,
      expires_at_ms: expiresAtMs,
      audience: "workspace",
      policy: "open",
      holder,
      allow_destructive: false,
      nonce: "22".repeat(16)
    },
    signature: "33".repeat(64)
  };
}

type McpRequest = { init: RequestInit; body: { device_id?: string; request?: { params?: { name?: string } } } };

let requests: string[];
let mcpRequests: McpRequest[];
let healthGate: ReturnType<typeof deferred>;
let tokensGate: ReturnType<typeof deferred>;

beforeEach(() => {
  forgetPrincipal();
  resetPrincipalCapabilityForTest();
  requests = [];
  mcpRequests = [];
  healthGate = deferred();
  tokensGate = deferred();
  localStorage.clear();
  localStorage.setItem("summrise.selected.device", MACHINE.id);
  window.history.replaceState(null, "", "#home");
  resetFleetRecord();
  resetJoinMarks();
  resetMachineDays();
  resetMachineRows();
  resetToolCatalogueCache();
  vi.stubGlobal("EventSource", undefined);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input), window.location.origin);
      requests.push(url.pathname);
      if (url.pathname === "/session") return json({ authenticated: true, via: "token" });
      if (url.pathname === "/fleet") return json([MACHINE]);
      // Held so refreshData stays in flight after /fleet has already given the page a machine.
      if (url.pathname === "/tokens") {
        await tokensGate.promise;
        return json([]);
      }
      // Held until the test releases it: the early /mcp must wait for this answer.
      if (url.pathname === "/health") {
        await healthGate.promise;
        return json({ version: "0.3.42", devices: 1, features: { assertion: 1 } });
      }
      if (url.pathname === "/principal/assertion") {
        const body = JSON.parse(String(init?.body ?? "{}")) as { holder?: string };
        return json(assertionFor(body.holder ?? ""));
      }
      if (url.pathname === "/mcp") {
        const body = JSON.parse(String(init?.body ?? "{}")) as McpRequest["body"];
        mcpRequests.push({ init: init ?? {}, body });
        const name = body.request?.params?.name;
        if (name === "monitor.list") return tool({ ok: true, interval_secs: 15, targets: [] });
        return tool([]);
      }
      if (url.pathname === "/audit") return json([]);
      if (url.pathname === "/audit/day") {
        return json({ client_calls: 0, failed: 0, console: 0, console_failed: 0, poll: 0, poll_failed: 0, unattributed: 0, unattributed_failed: 0 });
      }
      if (url.pathname === "/audit/source") return json({});
      if (url.pathname === "/installer") return json({ available: false });
      if (url.pathname === "/journal/read") {
        return json({ device: url.searchParams.get("device"), journal: true, oldest_seq: 0, last_seq: 0, rows: [], more: false, read_at_ms: Date.now(), unknown: false });
      }
      if (url.pathname === "/journal/day") {
        return json({
          device: url.searchParams.get("device"), journal: true, oldest_seq: 0, last_seq: 0, scanned: 0, more: false,
          calls: Object.fromEntries(["console", "panel", "mesh", "loopback", "unknown"].map((key) => [key, { calls: 0, failed: 0 }])),
          read_at_ms: Date.now(), unknown: false
        });
      }
      throw new Error(`Unexpected HTTP request: ${url.pathname}`);
    })
  );
});

afterEach(() => {
  forgetPrincipal();
  resetPrincipalCapabilityForTest();
  vi.unstubAllGlobals();
});

describe("first-load probe ordering", () => {
  it("starts /health before the hub reads, so the first monitor.list waits for assertion=1 and carries the credential", async () => {
    render(<App />);

    // /health must be in flight while /tokens still holds refreshData open — before any child's
    // /mcp has left. On the old order /health was not even requested until refreshData finished.
    await waitFor(() => expect(requests).toContain("/health"), { timeout: 5000 });
    await waitFor(() => expect(requests).toContain("/tokens"), { timeout: 5000 });

    // The monitor chip has a grant and has asked for its first monitor.list; the gated health probe
    // keeps that /mcp from going out credential-less.
    await waitFor(() => expect(document.querySelector('[data-monitor-state="loading"]')).not.toBeNull(), { timeout: 5000 });
    expect(mcpRequests).toHaveLength(0);
    expect(requests).not.toContain("/mcp");

    // Let the probe answer assertion support (and let refreshData finish). The waiting /mcp mints
    // first, then carries the credential on the wire.
    await act(async () => {
      healthGate.resolve();
      tokensGate.resolve();
    });
    await waitFor(() => expect(mcpRequests.length).toBeGreaterThan(0), { timeout: 5000 });
    await waitFor(() => expect(document.querySelector('[data-monitor-state="none-watched"]')).not.toBeNull(), { timeout: 5000 });

    for (const call of mcpRequests) {
      const headers = call.init.headers as Record<string, string>;
      expect(typeof headers[PRINCIPAL_CREDENTIAL_HEADER]).toBe("string");
    }
    const firstMcp = requests.indexOf("/mcp");
    expect(requests.indexOf("/health")).toBeGreaterThanOrEqual(0);
    expect(requests.indexOf("/health")).toBeLessThan(firstMcp);
    expect(requests.indexOf("/principal/assertion")).toBeGreaterThanOrEqual(0);
    expect(requests.indexOf("/principal/assertion")).toBeLessThan(firstMcp);
    expect(mcpRequests.some((call) => call.body.request?.params?.name === "monitor.list")).toBe(true);
  });
});
