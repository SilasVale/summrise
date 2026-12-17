import { afterEach, describe, expect, it, vi } from "vitest";
import { sendToolCall, ToolError, callTool } from "../terminal";
import { releasePageTxn, resetPageTxnForTest, PAGE_TXN_PURPOSE } from "../terminalTxn";
import { GROUP_MCP_PATH, LOCAL_MCP_PATH, enterLocalDoor, leaveLocalDoor, resetLocalDoorForTest, transportFor } from "../localDoor";

type Rpc = {
  jsonrpc: string;
  id: number;
  method: string;
  params?: { name?: string; arguments?: Record<string, unknown> };
};

function rpcText(text: string, isError = false): Response {
  return {
    ok: true,
    status: 200,
    statusText: "OK",
    text: async () =>
      JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        result: { content: [{ type: "text", text }], ...(isError ? { isError: true } : {}) }
      })
  } as unknown as Response;
}

type Handler = (request: Rpc, url: string, init?: RequestInit) => Response | Promise<Response>;

function stubFetch(handler: Handler) {
  const calls: { url: string; init?: RequestInit; body: Rpc }[] = [];
  const fetchMock = vi.fn(async (input: string, init?: RequestInit) => {
    const url = String(input);
    const body = JSON.parse(String(init?.body ?? "{}")) as Rpc;
    calls.push({ url, init, body });
    return handler(body, url, init);
  });
  vi.stubGlobal("fetch", fetchMock);
  return { calls, fetchMock };
}

const localGrant = { deviceId: "this-machine-0001", envelope: null };
const remoteGrant = { deviceId: "dev-attic-0002", envelope: null };

afterEach(() => {
  vi.unstubAllGlobals();
  resetPageTxnForTest();
  resetLocalDoorForTest();
  leaveLocalDoor();
});

describe("the local page's MCP door", () => {
  it("sends a raw JSON-RPC request to /api/local/mcp with no envelope, grant, device_id or credential", async () => {
    enterLocalDoor(localGrant.deviceId);
    const { calls } = stubFetch(() => rpcText(JSON.stringify({ sessions: [] })));
    const answer = await sendToolCall(localGrant, "terminal.list", {});
    expect(JSON.parse(answer)).toEqual({ sessions: [] });
    expect(calls).toHaveLength(1);
    expect(calls[0]!.url).toBe(LOCAL_MCP_PATH);
    expect(calls[0]!.init?.method).toBe("POST");
    expect(calls[0]!.init?.headers).toMatchObject({ "content-type": "application/json" });
    // The body IS the MCP client's request: no hub wrapper, no device id, no grant, no txn.
    expect(calls[0]!.body).toEqual({
      jsonrpc: "2.0",
      id: 1,
      method: "tools/call",
      params: { name: "terminal.list", arguments: {} }
    });
    expect(Object.keys(calls[0]!.body).sort()).toEqual(["id", "jsonrpc", "method", "params"]);
    expect(calls[0]!.init?.headers).not.toHaveProperty("authorization");
    expect(calls[0]!.init?.headers).not.toHaveProperty("x-summrise-principal-credential");
  });

  it("surfaces a device refusal from the local door as a device error with its sentence", async () => {
    enterLocalDoor(localGrant.deviceId);
    stubFetch(() => rpcText("files.read: no such file", true));
    const failure = await sendToolCall(localGrant, "files.read", { path: "/nope" }).catch((cause: unknown) => cause);
    expect(failure).toBeInstanceOf(ToolError);
    expect((failure as ToolError).fromDevice).toBe(true);
    expect((failure as ToolError).message).toBe("files.read: no such file");
  });
});

describe("the page's work transaction on the local door", () => {
  it("rides a device-scope txn.begin {purpose} umbrella with no hidden terminal session", async () => {
    enterLocalDoor(localGrant.deviceId);
    const { calls } = stubFetch((request) => {
      const name = request.params?.name;
      if (name === "txn.begin") return rpcText(JSON.stringify({ txn: "txn-1" }));
      return rpcText(JSON.stringify({ ok: true }));
    });
    const answer = await callTool(localGrant, "files.list", { path: "/" });
    expect(JSON.parse(answer)).toEqual({ ok: true });
    expect(calls.map((call) => call.body.params?.name)).toEqual(["txn.begin", "files.list"]);
    // Device-scope: purpose only, no session and no terminal.create hidden shell.
    expect(calls[0]!.body.params?.arguments).toEqual({ purpose: PAGE_TXN_PURPOSE });
    expect(calls[0]!.body.params?.arguments).not.toHaveProperty("session");
    expect(calls[1]!.body.params?.arguments).toEqual({ path: "/", txn: "txn-1" });
    expect(calls.every((call) => call.url === LOCAL_MCP_PATH)).toBe(true);
    // Reuse: the next Required call on the same device rides the same record.
    await callTool(localGrant, "files.list", { path: "/tmp" });
    expect(calls.map((call) => call.body.params?.name)).toEqual(["txn.begin", "files.list", "files.list"]);
    expect(calls[2]!.body.params?.arguments).toMatchObject({ txn: "txn-1" });
  });

  it("re-begins once and retries when the action reports txn_ended", async () => {
    enterLocalDoor(localGrant.deviceId);
    let begun = 0;
    const { calls } = stubFetch((request) => {
      const name = request.params?.name;
      if (name === "txn.begin") {
        begun += 1;
        return rpcText(JSON.stringify({ txn: `txn-${begun}` }));
      }
      const txn = request.params?.arguments?.txn;
      if (txn === "txn-1") return rpcText("files.list: txn_ended: the record ended", true);
      return rpcText(JSON.stringify({ ok: `${String(txn)}` }));
    });
    const answer = await callTool(localGrant, "files.list", { path: "/" });
    expect(JSON.parse(answer)).toEqual({ ok: "txn-2" });
    expect(calls.map((call) => call.body.params?.name)).toEqual(["txn.begin", "files.list", "txn.begin", "files.list"]);
    expect(calls[3]!.body.params?.arguments).toMatchObject({ txn: "txn-2" });
  });

  it("aborts the device-scope record on release instead of closing a hidden terminal", async () => {
    enterLocalDoor(localGrant.deviceId);
    const { calls } = stubFetch((request) => {
      if (request.params?.name === "txn.begin") return rpcText(JSON.stringify({ txn: "txn-9" }));
      return rpcText("{}");
    });
    await callTool(localGrant, "files.list", { path: "/" });
    expect(calls.some((call) => call.body.params?.name === "terminal.create")).toBe(false);
    await releasePageTxn(localGrant.deviceId);
    const last = calls[calls.length - 1]!;
    expect(last.url).toBe(LOCAL_MCP_PATH);
    expect(last.body.params?.name).toBe("txn.abort");
    expect(last.body.params?.arguments).toEqual({
      txn: "txn-9",
      reason: "the operator page released its work transaction"
    });
    expect(calls.some((call) => call.body.params?.name === "terminal.close")).toBe(false);
  });
});

describe("group machines through the device's group MCP proxy", () => {
  it("wraps the request with device_id and posts to /api/group/mcp, with no hub credential", async () => {
    enterLocalDoor(localGrant.deviceId);
    expect(transportFor(remoteGrant.deviceId)).toBe("group");
    const { calls } = stubFetch(() => rpcText(JSON.stringify({ sessions: [] })));
    await sendToolCall(remoteGrant, "terminal.list", {});
    expect(calls).toHaveLength(1);
    expect(calls[0]!.url).toBe(GROUP_MCP_PATH);
    expect(calls[0]!.init?.headers).not.toHaveProperty("authorization");
    expect(calls[0]!.body).toEqual({
      device_id: remoteGrant.deviceId,
      request: {
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: { name: "terminal.list", arguments: {} }
      }
    });
  });

  it("keeps this machine on the local door while a remote id on the same page takes the group door", async () => {
    enterLocalDoor(localGrant.deviceId);
    expect(transportFor(localGrant.deviceId)).toBe("local");
    expect(transportFor(remoteGrant.deviceId)).toBe("group");
    const { calls } = stubFetch(() => rpcText("{}"));
    await callTool(localGrant, "terminal.list", {});
    await callTool(remoteGrant, "terminal.list", {});
    expect(calls.map((call) => call.url)).toEqual([LOCAL_MCP_PATH, GROUP_MCP_PATH]);
    // No group call on the local machine: it must never carry a device_id wrapper.
    expect(calls[0]!.body).not.toHaveProperty("device_id");
  });

  it("is the hub transport for every id when the local door is not active", () => {
    expect(transportFor(localGrant.deviceId)).toBe("hub");
    expect(transportFor(remoteGrant.deviceId)).toBe("hub");
    enterLocalDoor(localGrant.deviceId);
    expect(transportFor(localGrant.deviceId)).toBe("local");
    leaveLocalDoor();
    expect(transportFor(localGrant.deviceId)).toBe("hub");
  });
});
