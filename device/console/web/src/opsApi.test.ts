// O1-L3 RED: the web must consume the L2 API, not invent data or receipts.
import { afterEach, describe, expect, it, vi } from "vitest";
import { postOpsTakeover, readOpsQuery } from "./opsApi";

afterEach(() => vi.unstubAllGlobals());

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), {
  status,
  headers: { "content-type": "application/json" }
});

describe("ops API reads and confirmed takeover", () => {
  it("reads /ops/query with bounded device, cursor and limit and returns the backend fields", async () => {
    const payload = {
      events: [{ id: "e1", ui_card: "browser" }], next: "c2", more: true,
      counts: { sessions: 1, calls: 1 }, source_states: { device: "live" },
      gaps: [{ from: 1, to: 2, reason: "not retained" }]
    };
    const fetch = vi.fn().mockResolvedValue(json(payload));
    vi.stubGlobal("fetch", fetch);
    const out = await readOpsQuery({ device: "dev-a", after: "c1", limit: 50 });
    expect(fetch).toHaveBeenCalledWith("/ops/query?device=dev-a&after=c1&limit=50", expect.any(Object));
    expect((fetch.mock.calls[0][1].headers as Headers).get("x-summrise-ops-capability"))
      .toBe("ops:view:redacted");
    expect(out).toEqual(payload);
  });

  it("raises a typed refusal with no events when the ops door is disabled", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(json({ error: "ops_disabled" }, 503)));
    await expect(readOpsQuery()).rejects.toMatchObject({ status: 503, code: "ops_disabled" });
  });

  it("posts an explicit confirm:true and returns only the receipt the backend read back", async () => {
    const receipt = {
      kind: "ops_takeover", trace: "ops-takeover-1", ts_ms: 1_000, status: 200,
      device_id: "dev-a", audited: true,
      recorded: { kind: "ops_takeover", trace: "ops-takeover-1", device_id: "dev-a" }
    };
    const answer = {
      receipt, viewer: "op", lease_ms: 30_000, ownership: "requested", device_ack: "pending"
    };
    const fetch = vi.fn().mockResolvedValue(json(answer));
    vi.stubGlobal("fetch", fetch);
    const out = await postOpsTakeover({ target: "dev-a", lease_ms: 30_000 }, true);
    expect(fetch).toHaveBeenCalledWith("/ops/takeover", expect.objectContaining({
      method: "POST",
      body: JSON.stringify({ target: "dev-a", lease_ms: 30_000, confirm: true })
    }));
    expect((fetch.mock.calls[0][1].headers as Headers).get("x-summrise-ops-capability"))
      .toBe("ops:takeover");
    expect(out.receipt).toEqual(receipt);
    expect(out.device_ack).toBe("pending");
    expect(Object.keys(out)).not.toContain("applied");
  });

  it("cannot send a takeover without the explicit confirmation argument", async () => {
    const fetch = vi.fn();
    vi.stubGlobal("fetch", fetch);
    // @ts-expect-error the second argument is the confirmation and cannot be omitted
    await expect(postOpsTakeover({ target: "dev-a" })).rejects.toThrow(/confirm/i);
    expect(fetch).not.toHaveBeenCalled();
  });

  it("surfaces confirmation_required as a refusal with no receipt", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(json({ error: "confirmation_required" }, 403)));
    await expect(postOpsTakeover({ target: "dev-a" }, true))
      .rejects.toMatchObject({ status: 403, code: "confirmation_required" });
  });
});
