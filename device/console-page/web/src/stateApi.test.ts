// `state.get` is the machine's own account of itself, and the page draws it directly. These tests
// pin the two halves that can lie: the transport (the grant is forwarded, a refusal keeps the
// device's sentence) and the untrusted JSON (nested health vs the flat fallback, a poisoned
// document, and event rows that are not events at all).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { deviceStateFailure, readDeviceState } from "./stateApi";
import { ToolError, type Grant } from "./terminal";

const grant: Grant = { deviceId: "device-1", envelope: null };

type Reply = { status?: number; statusText?: string; text?: string };

function answer(reply: Reply = {}): Response {
  const status = reply.status ?? 200;
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: reply.statusText ?? "OK",
    text: async () => reply.text ?? ""
  } as Response;
}

/** The MCP envelope `callTool` unwraps: the device's answer is TEXT inside result.content[0].text. */
function toolAnswer(payload: unknown): Response {
  const text = typeof payload === "string" ? payload : JSON.stringify(payload);
  return answer({
    text: JSON.stringify({ jsonrpc: "2.0", id: 1, result: { content: [{ type: "text", text }] } })
  });
}

let fetchMock: ReturnType<typeof vi.fn>;

beforeEach(() => {
  fetchMock = vi.fn();
  vi.stubGlobal("fetch", fetchMock);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

/** The rejection's message, so a test can assert on it without calling twice. */
async function failureOf(read: Promise<unknown>): Promise<Error> {
  try {
    await read;
  } catch (error) {
    expect(error).toBeInstanceOf(Error);
    return error as Error;
  }
  throw new Error("expected the read to reject");
}

describe("the call readDeviceState makes", () => {
  it("asks state.get for the named device and forwards the grant it was given", async () => {
    fetchMock.mockResolvedValue(toolAnswer({ health: { status: "ok" }, events: [] }));
    await readDeviceState({ deviceId: "device-1", envelope: { token: "signed" } });
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [path, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(path).toBe("/mcp");
    expect(init.method).toBe("POST");
    const body = JSON.parse(String(init.body)) as {
      device_id: string;
      grant?: unknown;
      request: { params: { name: string; arguments: unknown } };
    };
    expect(body.device_id).toBe("device-1");
    expect(body.grant).toEqual({ token: "signed" });
    expect(body.request.params).toEqual({ name: "state.get", arguments: {} });
  });

  it("omits the grant for the operator's own session", async () => {
    fetchMock.mockResolvedValue(toolAnswer({ events: [] }));
    await readDeviceState(grant);
    const init = (fetchMock.mock.calls[0] as [string, RequestInit])[1];
    const body = JSON.parse(String(init.body)) as Record<string, unknown>;
    expect("grant" in body).toBe(false);
  });
});

describe("what readDeviceState reads out of the answer", () => {
  it("prefers the nested health the device actually sends", async () => {
    fetchMock.mockResolvedValue(
      toolAnswer({
        health: { status: "degraded", version: "2.0.1", pid: 42, poisoned: false },
        status: "ok",
        release: "0.0.1",
        pid: 1,
        events: []
      })
    );
    const state = await readDeviceState(grant);
    expect(state).toMatchObject({ status: "degraded", release: "2.0.1", pid: 42, poisoned: false });
  });

  it("falls back to the flat fields an older device sent", async () => {
    fetchMock.mockResolvedValue(toolAnswer({ status: "ok", release: "1.0.0", version: "1.0.0", pid: 7 }));
    const state = await readDeviceState(grant);
    expect(state).toMatchObject({ status: "ok", release: "1.0.0", pid: 7, poisoned: false });
  });

  it("names a poisoned document even when the health does not", async () => {
    fetchMock.mockResolvedValueOnce(
      toolAnswer({ health: { status: "degraded", poisoned: false }, state: null })
    );
    expect((await readDeviceState(grant)).poisoned).toBe(true);

    fetchMock.mockResolvedValueOnce(
      toolAnswer({ health: { poisoned: true }, state: { some: "document" } })
    );
    expect((await readDeviceState(grant)).poisoned).toBe(true);

    fetchMock.mockResolvedValueOnce(toolAnswer({ poisoned: true }));
    expect((await readDeviceState(grant)).poisoned).toBe(true);
  });

  it("drops event rows that are not events and keeps the rest", async () => {
    fetchMock.mockResolvedValue(
      toolAnswer({
        events: [
          null,
          "call.finished",
          {},
          { event: "   " },
          {
            event: "call.finished",
            id: 4,
            tool: "files.list",
            decision: "allow",
            ok: true,
            transport: "mcp",
            ts_ms: 1712345678901
          },
          { event: "call.denied", decision: "deny", ok: false, id: "4", ts_ms: "soon" }
        ]
      })
    );
    const state = await readDeviceState(grant);
    expect(state.events).toEqual([
      {
        event: "call.finished",
        id: 4,
        tool: "files.list",
        decision: "allow",
        ok: true,
        transport: "mcp",
        tsMs: 1712345678901
      },
      { event: "call.denied", id: null, tool: null, decision: "deny", ok: false, transport: null, tsMs: null }
    ]);
  });

  it("keeps the device's refusal instead of drawing an empty record", async () => {
    fetchMock.mockResolvedValue(toolAnswer({ ok: false, error: "the device is shutting down" }));
    expect((await failureOf(readDeviceState(grant))).message).toBe("the device is shutting down");

    fetchMock.mockResolvedValue(toolAnswer({ ok: false }));
    expect((await failureOf(readDeviceState(grant))).message).toBe("the machine refused the read");

    fetchMock.mockResolvedValue(toolAnswer({ ok: false, error: 7 }));
    expect((await failureOf(readDeviceState(grant))).message).toBe("the machine refused the read");
  });

  it("refuses text or a non-object where the state should be", async () => {
    fetchMock.mockResolvedValue(toolAnswer("not json"));
    expect((await failureOf(readDeviceState(grant))).message).toBe(
      "the machine answered with text, not its state"
    );

    fetchMock.mockResolvedValue(toolAnswer([1, 2, 3]));
    expect((await failureOf(readDeviceState(grant))).message).toBe(
      "the machine answered state.get without an object"
    );

    fetchMock.mockResolvedValue(toolAnswer(null));
    expect((await failureOf(readDeviceState(grant))).message).toBe(
      "the machine answered state.get without an object"
    );
  });
});

describe("the sentence a failed read earns", () => {
  it("keeps the device's words when it gave them", () => {
    expect(deviceStateFailure(new ToolError("device not connected", 503))).toBe(
      "The machine's own record could not be read — device not connected"
    );
    expect(deviceStateFailure(new Error("weird answer"))).toBe(
      "The machine's own record could not be read — weird answer"
    );
  });

  it("falls back to this page's own sentence", () => {
    expect(deviceStateFailure(new ToolError("  ", 500))).toBe("The machine's own record could not be read.");
    expect(deviceStateFailure(new Error("   "))).toBe("The machine's own record could not be read.");
    expect(deviceStateFailure("boom")).toBe("The machine's own record could not be read.");
  });
});
