// Browser takeover is an action of Device > Screen now, not of the retired Ops workspace: the same
// two-step confirmation posts the machine id and the lease, and nothing is sent before it.
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ScreenPage } from "./ScreenPage";
import type { Grant } from "./terminal";

const mocks = vi.hoisted(() => ({ callTool: vi.fn() }));

vi.mock("./terminal", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./terminal")>();
  return { ...actual, callTool: mocks.callTool };
});

const grant: Grant = { deviceId: "dev-a", envelope: { token: "envelope" } };

const answer = {
  receipt: {
    kind: "ops_takeover",
    trace: "ops-takeover-1",
    ts_ms: 1_000,
    status: 200,
    device_id: "dev-a",
    audited: true,
    recorded: { kind: "ops_takeover", trace: "ops-takeover-1", device_id: "dev-a" }
  },
  viewer: "op",
  lease_ms: 30_000,
  ownership: "requested",
  device_ack: "pending"
};

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" }
  });

describe("Screen browser takeover", () => {
  beforeEach(() => {
    mocks.callTool.mockReset();
    mocks.callTool.mockImplementation(async (_grant, name) => {
      if (name === "browser.list") {
        return JSON.stringify([{ id: "page-1", title: "Page one", url: "https://example.test" }]);
      }
      if (name === "browser.screenshot") return JSON.stringify({ data: "AAAA", bytes: 3 });
      return JSON.stringify({ stopped: true });
    });
  });
  afterEach(() => vi.unstubAllGlobals());

  it("posts the machine target and lease only after the explicit confirmation", async () => {
    const fetch = vi.fn().mockResolvedValue(json(answer));
    vi.stubGlobal("fetch", fetch);
    render(
      <ScreenPage grant={grant} deviceId="dev-a" view="browser" onViewChange={() => undefined} />
    );
    // The browser view has listed its pages before the takeover card is exercised.
    await screen.findByText("1 page.");

    fireEvent.click(screen.getByRole("button", { name: "Take over browser" }));
    expect(fetch).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("checkbox", { name: /confirm/i }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm takeover" }));

    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(1));
    const [path, init] = fetch.mock.calls[0];
    expect(path).toBe("/ops/takeover");
    expect(init).toEqual(expect.objectContaining({ method: "POST" }));
    expect(JSON.parse(init.body as string)).toEqual({
      target: "dev-a",
      lease_ms: 30_000,
      confirm: true
    });
    expect((init.headers as Headers).get("x-summrise-ops-capability")).toBe("ops:takeover");

    // The receipt is the backend's, and the card never claims ownership from it.
    await screen.findByText(/ops-takeover-1/);
    expect(screen.getByText(/waiting for the machine to acknowledge/)).toBeTruthy();
  });

  it("says the machine is offline instead of inviting a doomed takeover", async () => {
    render(
      <ScreenPage
        grant={grant}
        deviceId="dev-a"
        view="browser"
        onViewChange={() => undefined}
        deviceOnline={false}
      />
    );
    expect(await screen.findByText(/machine is offline; takeover needs it reachable/i)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Take over browser" })).toBeNull();
  });
});
