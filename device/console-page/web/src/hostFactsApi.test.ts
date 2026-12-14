// The live machine read: a button spends one round trip, and the page must either draw the real
// facts or say why not. The parse is the untrusted half (the answer is a blind cast to HostFacts),
// so these tests pin the shapes it rejects and the refusal it keeps verbatim.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { hostFactsFailure, readHostFacts } from "./hostFactsApi";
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

async function failureOf(read: Promise<unknown>): Promise<Error> {
  try {
    await read;
  } catch (error) {
    expect(error).toBeInstanceOf(Error);
    return error as Error;
  }
  throw new Error("expected the read to reject");
}

describe("readHostFacts", () => {
  it("asks host.facts for the named device and returns the facts it answered", async () => {
    fetchMock.mockResolvedValue(
      toolAnswer({ os: { name: "Windows", version: "11" }, machine: "DESKTOP-1", cpu: { cores: 8 } })
    );
    const facts = await readHostFacts(grant);
    expect(facts.os?.name).toBe("Windows");
    expect(facts.machine).toBe("DESKTOP-1");
    expect(facts.cpu?.cores).toBe(8);

    const [path, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(path).toBe("/mcp");
    const body = JSON.parse(String(init.body)) as {
      device_id: string;
      request: { params: { name: string; arguments: unknown } };
    };
    expect(body.device_id).toBe("device-1");
    expect(body.request.params).toEqual({ name: "host.facts", arguments: {} });
  });

  it("keeps the device's refusal verbatim", async () => {
    fetchMock.mockResolvedValue(toolAnswer({ ok: false, error: "device busy" }));
    expect((await failureOf(readHostFacts(grant))).message).toBe("device busy");

    fetchMock.mockResolvedValue(toolAnswer({ ok: false }));
    expect((await failureOf(readHostFacts(grant))).message).toBe("the machine refused the read");
  });

  it("refuses text or a non-object where the facts should be", async () => {
    fetchMock.mockResolvedValue(toolAnswer("not json"));
    expect((await failureOf(readHostFacts(grant))).message).toBe(
      "the machine answered with text, not its facts"
    );

    fetchMock.mockResolvedValue(toolAnswer(["os"]));
    expect((await failureOf(readHostFacts(grant))).message).toBe(
      "the machine answered host.facts without an object"
    );

    fetchMock.mockResolvedValue(toolAnswer(null));
    expect((await failureOf(readHostFacts(grant))).message).toBe(
      "the machine answered host.facts without an object"
    );
  });
});

describe("hostFactsFailure", () => {
  it("keeps the device's words when it gave them", () => {
    expect(hostFactsFailure(new ToolError("device not connected", 503))).toBe(
      "The machine's facts could not be read — device not connected"
    );
    expect(hostFactsFailure(new Error("weird answer"))).toBe(
      "The machine's facts could not be read — weird answer"
    );
  });

  it("falls back to this page's own sentence", () => {
    expect(hostFactsFailure(new ToolError(" ", 500))).toBe("The machine's facts could not be read.");
    expect(hostFactsFailure(new Error("  "))).toBe("The machine's facts could not be read.");
    expect(hostFactsFailure("boom")).toBe("The machine's facts could not be read.");
  });
});
