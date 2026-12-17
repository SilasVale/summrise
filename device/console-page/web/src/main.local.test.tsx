import { render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { checkEntryIdentity } from "./entryIdentity";
import { resetDeviceLocalBootstrapForTest } from "./deviceLocal";
import { EntryGate } from "./main";

// The boot's decision is the subject; the identity gate's own network logic stays out of it, and
// App is a probe so the local path proves which session the boot handed over without booting the
// whole page.
vi.mock("./entryIdentity", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./entryIdentity")>();
  return { ...actual, checkEntryIdentity: vi.fn() };
});
vi.mock("./App", () => ({
  App: ({ initialSession }: { initialSession?: { scope?: string; name?: string } | null }) => (
    <p data-testid="app-probe">
      {initialSession ? `local page ${initialSession.scope}:${initialSession.name}` : "hub page"}
    </p>
  )
}));

const identity = vi.mocked(checkEntryIdentity);

function json(status: number, body: unknown): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
    text: async () => JSON.stringify(body)
  } as unknown as Response;
}

function requestedUrls(fetchMock: { mock: { calls: unknown[][] } }): string[] {
  return fetchMock.mock.calls.map((call) => {
    const input = call[0];
    return typeof input === "string" ? input : input instanceof URL ? input.toString() : String(input);
  });
}

beforeEach(() => {
  identity.mockReset();
  resetDeviceLocalBootstrapForTest();
  window.history.replaceState(null, "", "/");
});

afterEach(() => {
  vi.unstubAllGlobals();
  resetDeviceLocalBootstrapForTest();
  window.history.replaceState(null, "", "/");
});

describe("EntryGate boot scope", () => {
  it("mounts the local-first page from /session alone: no entry-identity or panel-bootstrap read", async () => {
    const fetchMock = vi.fn(async (input: string | URL | Request) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (url === "/session") {
        return json(200, {
          authenticated: true,
          via: "local",
          scope: "local",
          device_id: "dev-1",
          name: "workshop",
          version: "2.2.0"
        });
      }
      return json(404, { error: "not_found" });
    });
    vi.stubGlobal("fetch", fetchMock);

    render(<EntryGate />);

    expect(await screen.findByTestId("app-probe")).toHaveTextContent("local page local:workshop");
    const urls = requestedUrls(fetchMock);
    expect(urls).toEqual(["/session"]);
    expect(identity).not.toHaveBeenCalled();
    expect(urls.some((url) => url.startsWith("/entry/identity"))).toBe(false);
    expect(urls.some((url) => url.startsWith("/api/panel/bootstrap"))).toBe(false);
  });

  it("keeps the hub boot (entry identity + panel bootstrap) when /session is not local", async () => {
    const fetchMock = vi.fn(async (input: string | URL | Request) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (url === "/session") return json(200, { authenticated: false, scope: "hub" });
      return json(404, { error: "not_found" });
    });
    vi.stubGlobal("fetch", fetchMock);
    identity.mockResolvedValue({ status: "not-entry-origin" });

    render(<EntryGate />);

    expect(await screen.findByTestId("app-probe")).toHaveTextContent("hub page");
    const urls = requestedUrls(fetchMock);
    expect(urls).toContain("/session");
    expect(urls).toContain("/api/panel/bootstrap");
    expect(identity).toHaveBeenCalledTimes(1);
  });

  it("keeps the legacy /console-app boot without probing /session first", async () => {
    window.history.replaceState(null, "", "/console-app");
    const fetchMock = vi.fn(async () => json(404, { error: "not_found" }));
    vi.stubGlobal("fetch", fetchMock);
    identity.mockResolvedValue({ status: "not-entry-origin" });

    render(<EntryGate />);

    expect(await screen.findByTestId("app-probe")).toHaveTextContent("hub page");
    const urls = requestedUrls(fetchMock);
    expect(urls).not.toContain("/session");
    expect(urls).toContain("/api/panel/bootstrap");
    expect(identity).toHaveBeenCalledTimes(1);
  });
});
