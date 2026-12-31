// B2b: the page's persistent session-bound work transaction, tested through the real transport.
//
// `callTool` is the page's one `/mcp` call site. These tests mock only `fetch`, so the real
// `callTool`, `ToolError`, `principalFetch` and umbrella manager run end to end: the umbrella is
// created once and reused, the transaction id appears in the `/mcp` body's tool arguments only for
// the Required no-session tools, a lost/ended transaction is adopted or re-begun exactly once, and
// the hidden session is filtered out of the page's `terminal.list` answers.
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});

import { callTool, ToolError, type Grant } from "./terminal";
import { useReleasePageTxnOnUnmount } from "./terminalWorkspaceHelpers";
import {
  PAGE_REQUIRED_NO_SESSION_TOOLS,
  PAGE_TXN_IDLE_MS,
  PAGE_TXN_PURPOSE,
  PAGE_TXN_SESSION_GOAL,
  filterPageSessions,
  pageTxnNeeded,
  releasePageTxn,
  resetPageTxnForTest
} from "./terminalTxn";

const grant: Grant = { deviceId: "device-1", envelope: null };

type McpCall = { deviceId: string; name: string; args: Record<string, unknown> };

function textResult(value: unknown): Response {
  return new Response(
    JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      result: { content: [{ type: "text", text: typeof value === "string" ? value : JSON.stringify(value) }] }
    }),
    { status: 200, headers: { "content-type": "application/json" } }
  );
}

/** A tool-level device refusal (`isError`), with optional structured facts beside the sentence. */
function deviceRefusal(message: string, data?: unknown): Response {
  return new Response(
    JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      result: {
        isError: true,
        content: [{ type: "text", text: message }],
        ...(data === undefined ? {} : { structuredContent: data })
      }
    }),
    { status: 200, headers: { "content-type": "application/json" } }
  );
}

let calls: McpCall[];
let handler: (call: McpCall) => Response | Promise<Response>;
let fetchMock: ReturnType<typeof vi.fn>;

beforeEach(() => {
  resetPageTxnForTest();
  calls = [];
  fetchMock = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
    const body = JSON.parse(String(init?.body)) as {
      device_id: string;
      request: { params: { name: string; arguments?: Record<string, unknown> } };
    };
    const call = {
      deviceId: body.device_id,
      name: body.request.params.name,
      args: body.request.params.arguments ?? {}
    };
    calls.push(call);
    return handler(call);
  });
  vi.stubGlobal("fetch", fetchMock);
});

afterEach(() => {
  resetPageTxnForTest();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

/** The calls a hidden-session test cares about; `host.facts` is the shell lookup before a create. */
const toolCalls = () => calls.filter((call) => call.name !== "host.facts");
const names = () => toolCalls().map((call) => call.name);

/** What a cooperative device answers for the page's hidden session and ordinary reads. */
function defaultHandler(call: McpCall): Response {
  switch (call.name) {
    case "host.facts":
      return textResult({ os: { name: "Linux" }, terminal_shell: null });
    case "terminal.create":
      return textResult({ id: "work-1" });
    case "txn.begin":
      return textResult({ txn: `txn-for-${String(call.args.session)}`, started_at_ms: 1, goal_at_start: null });
    case "terminal.close":
      return textResult({ closed: true });
    case "terminal.list":
      return textResult([]);
    case "terminal.read":
      return textResult({ data: "", cursor: 0 });
    case "terminal.write":
      return textResult({});
    case "terminal.resize":
      return textResult({ rows: 24, cols: 80 });
    case "terminal.screen":
      return textResult({ lines: [] });
    case "txn.commit":
    case "txn.abort":
      return textResult({ txn: String(call.args.txn), state: call.name === "txn.commit" ? "committed" : "aborted" });
    case "files.list":
      return textResult([]);
    case "files.read":
      return textResult("");
    case "files.write":
      return textResult({ path: String(call.args.path), bytes: 1 });
    case "files.mkdir":
      return textResult({ path: String(call.args.path) });
    case "runs.exec":
      return textResult({ id: "run-1", exit_code: 0, stdout: "", stderr: "", timed_out: false });
    default:
      return textResult({ ok: true });
  }
}

/** Read one of the page's literal Rust registries so the policy table cannot drift silently. */
function rustStringArray(source: string, constant: string): string[] {
  const match = new RegExp(`pub const ${constant}[^=]*=\\s*&\\[([\\s\\S]*?)\\];`).exec(source);
  if (!match) throw new Error(`device/core did not declare ${constant}`);
  return [...match[1].matchAll(/"([^"]+)"/g)].map((entry) => entry[1]);
}

describe("the page's Required-no-session policy is pinned to the device registry", () => {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const registryDir = path.resolve(here, "../../../core/src");
  const registry = readFileSync(path.join(registryDir, "registry/txn.rs"), "utf8");
  const bootstrap = rustStringArray(registry, "BOOTSTRAP_TXNS");
  const exempt = rustStringArray(registry, "EXEMPT_READ_TXNS");
  const declared = new Set<string>();
  for (const file of readdirSync(path.join(registryDir, "capabilities"))) {
    if (!file.endsWith(".rs")) continue;
    const source = readFileSync(path.join(registryDir, "capabilities", file), "utf8");
    for (const match of source.matchAll(/name:\s*"([a-z0-9_]+\.[a-z0-9_]+)"/g)) declared.add(match[1]);
  }

  it("names exactly the 35 page-used Required no-session tools", () => {
    expect([...PAGE_REQUIRED_NO_SESSION_TOOLS].sort()).toEqual(
      [
        "browser.close",
        "browser.eval",
        "browser.navigate",
        "browser.open",
        "browser.screenshot",
        "browser.shutdown",
        "files.list",
        "files.mkdir",
        "files.read",
        "files.write",
        "host.restart",
        "loops.start",
        "loops.stop",
        "memory.append",
        "memory.delete",
        "memory.list",
        "memory.search",
        "memory.update",
        "monitor.add",
        "monitor.probe",
        "monitor.remove",
        "plugins.add",
        "plugins.logs",
        "plugins.remove",
        "plugins.restart",
        "records.delete",
        "records.get",
        "records.list",
        "records.manage",
        "records.restore",
        "records.search",
        "runs.exec",
        "screen.capture",
        "system.net_test",
        "system.process_kill"
      ].sort()
    );
  });

  it("every listed tool is a declared Required tool and is neither bootstrap nor exempt", () => {
    expect(bootstrap).toEqual(["terminal.create"]);
    for (const tool of PAGE_REQUIRED_NO_SESSION_TOOLS) {
      expect(declared.has(tool), `${tool} is not declared by device/core`).toBe(true);
      expect(bootstrap, `${tool} is a bootstrap tool`).not.toContain(tool);
      expect(exempt, `${tool} is exempt from transactions`).not.toContain(tool);
      expect(tool.startsWith("terminal."), `${tool} names a session`).toBe(false);
      expect(tool.startsWith("txn."), `${tool} is control plane`).toBe(false);
    }
  });

  it("injects only when the tool is listed, names no session, and carries no explicit txn", () => {
    expect(pageTxnNeeded("files.read", { path: "a" })).toBe(true);
    expect(pageTxnNeeded("files.read", { path: "a", txn: "caller" })).toBe(false);
    expect(pageTxnNeeded("files.read", { path: "a", txn: null })).toBe(false);
    expect(pageTxnNeeded("files.read", { path: "a", session: "s1" })).toBe(false);
    expect(pageTxnNeeded("terminal.read", { id: "s1" })).toBe(false);
    expect(pageTxnNeeded("terminal.create", { kind: "pty" })).toBe(false);
    expect(pageTxnNeeded("txn.begin", { purpose: "x" })).toBe(false);
    expect(pageTxnNeeded("txn.commit", { txn: "t" })).toBe(false);
    expect(pageTxnNeeded("host.facts", {})).toBe(false);
    expect(pageTxnNeeded("runs.list", {})).toBe(false);
    // The page no longer writes record content: the AI saves and updates records through MCP,
    // so these two tools must not be tagged with the page's work transaction.
    expect(pageTxnNeeded("records.save", { title: "t" })).toBe(false);
    expect(pageTxnNeeded("records.update", { id: "rec-1", revision: 1 })).toBe(false);
    expect(pageTxnNeeded("records.search", { query: "q" })).toBe(true);
    expect(pageTxnNeeded("records.manage", { id: "r", op: "purge" })).toBe(true);
    expect(pageTxnNeeded("loops.stop", { loop_id: "l" })).toBe(true);
    expect(pageTxnNeeded("memory.append", { text: "x" })).toBe(true);
    expect(pageTxnNeeded("unknown.tool", {})).toBe(false);
  });
});

describe("one hidden session-bound umbrella per device", () => {
  beforeEach(() => {
    handler = defaultHandler;
  });

  it("creates one hidden pty session and one transaction, and reuses both across actions", async () => {
    await callTool(grant, "files.list", {});
    await callTool(grant, "files.read", { path: "notes.txt" });
    await callTool(grant, "memory.list", {});

    expect(names()).toEqual(["terminal.create", "txn.begin", "files.list", "files.read", "memory.list"]);
    expect(toolCalls()[0].args).toEqual({ kind: "pty", goal: PAGE_TXN_SESSION_GOAL });
    expect(toolCalls()[1].args).toEqual({ session: "work-1", purpose: PAGE_TXN_PURPOSE });
    // The injected id is in the /mcp body's tool arguments, and nowhere else in the envelope.
    expect(toolCalls()[2].args).toEqual({ txn: "txn-for-work-1" });
    expect(toolCalls()[3].args).toEqual({ path: "notes.txt", txn: "txn-for-work-1" });
    expect(toolCalls()[4].args).toEqual({ txn: "txn-for-work-1" });
    const sent = JSON.parse(String((fetchMock.mock.calls[3] as [string, RequestInit])[1].body));
    expect(sent.device_id).toBe(grant.deviceId);
    expect(sent.request.params.arguments.txn).toBe("txn-for-work-1");
  });

  it("passes the operator-configured host shell to the hidden pty", async () => {
    handler = (call) => {
      if (call.name === "host.facts") {
        return textResult({ os: { name: "Windows" }, terminal_shell: "C:\\Windows\\System32\\cmd.exe" });
      }
      return defaultHandler(call);
    };
    await callTool(grant, "files.list", {});
    expect(calls.filter((call) => call.name === "terminal.create").map((call) => call.args)).toEqual([
      { kind: "pty", shell: "C:\\Windows\\System32\\cmd.exe", goal: PAGE_TXN_SESSION_GOAL }
    ]);
  });

  it("fails with the env-var next action when a Windows device reports no configured shell", async () => {
    handler = (call) => {
      if (call.name === "host.facts") {
        return textResult({ os: { name: "Windows" }, terminal_shell: null });
      }
      return defaultHandler(call);
    };
    await expect(callTool(grant, "files.list", {})).rejects.toThrow(/terminal_shell_required/);
    await expect(callTool(grant, "files.list", {})).rejects.toThrow(/SUMMRISE_TERMINAL_SHELL/);
    expect(calls.some((call) => call.name === "terminal.create")).toBe(false);
  });

  it("never injects txn into terminal.*, txn.*, bootstrap/exempt tools, or a call with an explicit txn", async () => {
    await callTool(grant, "terminal.create", { kind: "pty" });
    await callTool(grant, "terminal.list", {});
    await callTool(grant, "terminal.read", { id: "op-1" });
    await callTool(grant, "terminal.write", { id: "op-1", data: "x" });
    await callTool(grant, "terminal.resize", { id: "op-1", rows: 24, cols: 80 });
    await callTool(grant, "terminal.screen", { id: "op-1" });
    await callTool(grant, "terminal.close", { id: "op-1" });
    await callTool(grant, "txn.begin", { session: "op-1", purpose: "the operator's terminal session" });
    await callTool(grant, "txn.commit", { txn: "txn-for-op-1" });
    await callTool(grant, "txn.abort", { txn: "txn-for-op-1" });
    await callTool(grant, "host.facts", {});
    await callTool(grant, "runs.list", {});
    await callTool(grant, "runs.status", { id: "run-1" });
    await callTool(grant, "browser.list", {});
    await callTool(grant, "monitor.list", {});
    await callTool(grant, "plugins.list", {});
    await callTool(grant, "plugins.inspect", { path: "/opt/p" });
    await callTool(grant, "state.get", {});
    await callTool(grant, "forward.list", {});
    await callTool(grant, "system.process_list", {});
    await callTool(grant, "files.write", { path: "a", content: "b", txn: "caller-txn" });

    for (const call of calls.slice(0, -1)) {
      // `txn.commit`/`txn.abort` name the record they end in their own `txn` argument; those are
      // the caller's explicit ids, not an injected umbrella.
      if (call.name === "txn.commit" || call.name === "txn.abort") {
        expect(call.args.txn).toBe("txn-for-op-1");
        continue;
      }
      expect(Object.prototype.hasOwnProperty.call(call.args, "txn"), `${call.name} got a txn`).toBe(false);
    }
    expect(calls.at(-1)?.name).toBe("files.write");
    expect(calls.at(-1)?.args).toEqual({ path: "a", content: "b", txn: "caller-txn" });
    // No hidden session was created for any of these calls.
    expect(calls.some((call) => call.name === "terminal.create" && call.args.goal === PAGE_TXN_SESSION_GOAL)).toBe(false);
    // Only the caller's own txn arguments (the two txn.* endings and files.write) carried a txn;
    // the manager added none.
    expect(calls.filter((call) => Object.prototype.hasOwnProperty.call(call.args, "txn"))).toHaveLength(3);
  });

  it("shares one in-flight create+begin among simultaneous Required calls", async () => {
    let releaseCreate!: () => void;
    const createGate = new Promise<void>((resolve) => {
      releaseCreate = resolve;
    });
    let createStarted!: () => void;
    const started = new Promise<void>((resolve) => {
      createStarted = resolve;
    });
    let creates = 0;
    let begins = 0;
    handler = async (call) => {
      if (call.name === "terminal.create") {
        creates += 1;
        createStarted();
        await createGate;
        return textResult({ id: "work-1" });
      }
      if (call.name === "txn.begin") {
        begins += 1;
        return textResult({ txn: "txn-1" });
      }
      if (call.name === "files.list") return textResult([]);
      if (call.name === "files.read") return textResult("ok");
      return defaultHandler(call);
    };

    const first = callTool(grant, "files.list", {});
    const second = callTool(grant, "files.read", { path: "a" });
    await started;
    // Let the second call reach the shared ensure before the create is answered.
    await new Promise((resolve) => setTimeout(resolve, 10));
    releaseCreate();
    const [listed, read] = await Promise.all([first, second]);
    expect(JSON.parse(listed)).toEqual([]);
    expect(read).toBe("ok");
    expect(creates).toBe(1);
    expect(begins).toBe(1);
    expect(names().filter((name) => name === "files.list")).toHaveLength(1);
    expect(names().filter((name) => name === "files.read")).toHaveLength(1);
    expect(calls.find((call) => call.name === "files.list")?.args).toEqual({ txn: "txn-1" });
    expect(calls.find((call) => call.name === "files.read")?.args).toEqual({ path: "a", txn: "txn-1" });
  });

  it("keeps one umbrella per device and re-creates after release", async () => {
    let nextSession = 0;
    handler = (call) => {
      if (call.name === "terminal.create") {
        nextSession += 1;
        return textResult({ id: `work-${nextSession}` });
      }
      if (call.name === "txn.begin") return textResult({ txn: `txn-${String(call.args.session)}` });
      return defaultHandler(call);
    };

    await callTool(grant, "files.list", {});
    await releasePageTxn(grant.deviceId, { reason: "test" });
    expect(calls.filter((call) => call.name === "terminal.close").map((call) => call.args)).toEqual([{ id: "work-1" }]);
    // Cleanup ends the session (which auto-aborts the txn); it does not commit or abort first,
    // because a client's terminal.close is itself gated once the transaction has ended.
    expect(calls.some((call) => call.name === "txn.commit" || call.name === "txn.abort")).toBe(false);

    await callTool(grant, "files.read", { path: "a" });
    const created = calls.filter((call) => call.name === "terminal.create");
    expect(created.map((call) => call.args.goal)).toEqual([PAGE_TXN_SESSION_GOAL, PAGE_TXN_SESSION_GOAL]);
    expect(calls.filter((call) => call.name === "txn.begin").map((call) => call.args.session)).toEqual(["work-1", "work-2"]);
    expect(calls.at(-1)?.args).toEqual({ path: "a", txn: "txn-work-2" });
  });

  it("closes the hidden session (with keepalive) on pagehide", async () => {
    await callTool(grant, "files.list", {});
    window.dispatchEvent(new Event("pagehide"));
    await vi.waitFor(() => expect(calls.some((call) => call.name === "terminal.close")).toBe(true));
    expect(calls.filter((call) => call.name === "terminal.close").map((call) => call.args)).toEqual([{ id: "work-1" }]);
    const closeCall = fetchMock.mock.calls.find((entry) => {
      const body = JSON.parse(String((entry as [string, RequestInit])[1].body));
      return body?.request?.params?.name === "terminal.close";
    }) as [string, RequestInit] | undefined;
    expect(closeCall?.[1].keepalive).toBe(true);
  });

  it("closes the hidden session after the idle window", async () => {
    vi.useFakeTimers();
    await callTool(grant, "files.list", {});
    expect(calls.some((call) => call.name === "terminal.close")).toBe(false);
    await vi.advanceTimersByTimeAsync(PAGE_TXN_IDLE_MS);
    expect(calls.filter((call) => call.name === "terminal.close").map((call) => call.args)).toEqual([{ id: "work-1" }]);
  });

  it("closes the hidden session when the device-keyed workspace unmounts", async () => {
    await callTool(grant, "files.list", {});
    const ref = { current: grant };
    const { unmount } = renderHook(() => useReleasePageTxnOnUnmount(ref));
    unmount();
    await vi.waitFor(() => expect(calls.some((call) => call.name === "terminal.close")).toBe(true));
    expect(calls.filter((call) => call.name === "terminal.close").map((call) => call.args)).toEqual([{ id: "work-1" }]);
  });
});

describe("adoption, re-begin and honest failures", () => {
  it("adopts a matching txn_already_open from the refusal's structured facts", async () => {
    handler = (call) => {
      if (call.name === "terminal.create") return textResult({ id: "work-1" });
      if (call.name === "txn.begin") {
        return deviceRefusal(
          "txn.begin: txn_already_open: a transaction is already open for that scope; commit or abort it first",
          { txn: "adopted-txn", purpose: PAGE_TXN_PURPOSE }
        );
      }
      return defaultHandler(call);
    };
    await callTool(grant, "files.list", {});
    expect(names()).toEqual(["terminal.create", "txn.begin", "files.list"]);
    expect(toolCalls()[2].args).toEqual({ txn: "adopted-txn" });
  });

  it("does not adopt another purpose's txn_already_open; it reports the device's refusal", async () => {
    handler = (call) => {
      if (call.name === "terminal.create") return textResult({ id: "work-1" });
      if (call.name === "txn.begin") {
        return deviceRefusal(
          "txn.begin: txn_already_open: a transaction is already open for that scope; commit or abort it first",
          { txn: "foreign-txn", purpose: "the operator's terminal session" }
        );
      }
      return defaultHandler(call);
    };
    await expect(callTool(grant, "files.list", {})).rejects.toMatchObject({
      message: expect.stringContaining("txn_already_open"),
      fromDevice: true
    });
    expect(names()).toEqual(["terminal.create", "txn.begin"]);
    expect(calls.some((call) => call.name === "files.list")).toBe(false);
    // The refused session is kept: the next call re-begins on the same hidden session instead of
    // creating another one and leaking a shell.
    await expect(callTool(grant, "files.list", {})).rejects.toMatchObject({
      message: expect.stringContaining("txn_already_open")
    });
    expect(names()).toEqual(["terminal.create", "txn.begin", "txn.begin"]);
    expect(calls.filter((call) => call.name === "txn.begin").map((call) => call.args.session)).toEqual([
      "work-1",
      "work-1"
    ]);
  });

  it.each([
    ["txn_ended", "files.list: txn_ended: that transaction has ended; begin a new one"],
    ["txn_unknown", "files.list: txn_unknown: no transaction with that id is open on this device"]
  ])("re-begins once on %s and retries the action", async (_kind, refusal) => {
    let begins = 0;
    let lists = 0;
    handler = (call) => {
      if (call.name === "terminal.create") return textResult({ id: "work-1" });
      if (call.name === "txn.begin") {
        begins += 1;
        return textResult({ txn: `txn-${begins}` });
      }
      if (call.name === "files.list") {
        lists += 1;
        if (lists === 1) return deviceRefusal(refusal);
        return textResult([{ name: "notes.txt", kind: "file", len: 1 }]);
      }
      return defaultHandler(call);
    };
    const answer = await callTool(grant, "files.list", {});
    expect(JSON.parse(answer)).toEqual([{ name: "notes.txt", kind: "file", len: 1 }]);
    expect(names()).toEqual(["terminal.create", "txn.begin", "files.list", "txn.begin", "files.list"]);
    expect(calls.filter((call) => call.name === "txn.begin").map((call) => call.args)).toEqual([
      { session: "work-1", purpose: PAGE_TXN_PURPOSE },
      { session: "work-1", purpose: PAGE_TXN_PURPOSE }
    ]);
    expect(calls.filter((call) => call.name === "files.list").map((call) => call.args.txn)).toEqual(["txn-1", "txn-2"]);
  });

  it("re-begins once and adopts when the recovery itself meets txn_already_open", async () => {
    let begins = 0;
    let lists = 0;
    handler = (call) => {
      if (call.name === "terminal.create") return textResult({ id: "work-1" });
      if (call.name === "txn.begin") {
        begins += 1;
        if (begins === 1) return textResult({ txn: "txn-1" });
        return deviceRefusal(
          "txn.begin: txn_already_open: a transaction is already open for that scope; commit or abort it first",
          { txn: "txn-adopted", purpose: PAGE_TXN_PURPOSE }
        );
      }
      if (call.name === "files.list") {
        lists += 1;
        if (lists === 1) return deviceRefusal("files.list: txn_ended: that transaction has ended; begin a new one");
        return textResult([{ name: "ok", kind: "file", len: 0 }]);
      }
      return defaultHandler(call);
    };
    await callTool(grant, "files.list", {});
    expect(calls.filter((call) => call.name === "files.list").map((call) => call.args.txn)).toEqual([
      "txn-1",
      "txn-adopted"
    ]);
  });

  it("shares one recovery re-begin between concurrent callers with the same stale transaction", async () => {
    let begins = 0;
    handler = (call) => {
      if (call.name === "terminal.create") return textResult({ id: "work-1" });
      if (call.name === "txn.begin") {
        begins += 1;
        return textResult({ txn: `txn-${begins}` });
      }
      if (call.name === "files.list") {
        return call.args.txn === "txn-1"
          ? deviceRefusal("files.list: txn_ended: that transaction has ended; begin a new one")
          : textResult([{ name: "ok", kind: "file", len: 0 }]);
      }
      if (call.name === "files.read") {
        return call.args.txn === "txn-1"
          ? deviceRefusal("files.read: txn_ended: that transaction has ended; begin a new one")
          : textResult("recovered");
      }
      return defaultHandler(call);
    };
    const [listed, read] = await Promise.all([
      callTool(grant, "files.list", {}),
      callTool(grant, "files.read", { path: "a" })
    ]);
    expect(JSON.parse(listed)).toEqual([{ name: "ok", kind: "file", len: 0 }]);
    expect(read).toBe("recovered");
    // One create, one initial begin, one shared re-begin, and one retry per action.
    expect(calls.filter((call) => call.name === "terminal.create")).toHaveLength(1);
    expect(calls.filter((call) => call.name === "txn.begin").map((call) => call.args.session)).toEqual([
      "work-1",
      "work-1"
    ]);
    for (const name of ["files.list", "files.read"]) {
      expect(calls.filter((call) => call.name === name).map((call) => call.args.txn)).toEqual([
        "txn-1",
        "txn-2"
      ]);
    }
  });

  it("does not loop when the retry also fails on its transaction", async () => {
    let lists = 0;
    handler = (call) => {
      if (call.name === "terminal.create") return textResult({ id: "work-1" });
      if (call.name === "txn.begin") return textResult({ txn: "txn-1" });
      if (call.name === "files.list") {
        lists += 1;
        return deviceRefusal("files.list: txn_ended: that transaction has ended; begin a new one");
      }
      return defaultHandler(call);
    };
    await expect(callTool(grant, "files.list", {})).rejects.toMatchObject({
      message: "files.list: txn_ended: that transaction has ended; begin a new one"
    });
    expect(lists).toBe(2);
    expect(calls.filter((call) => call.name === "txn.begin")).toHaveLength(2);
  });

  it("does not mistake another sentence containing txn_ended for the transaction gate", async () => {
    handler = (call) => {
      if (call.name === "terminal.create") return textResult({ id: "work-1" });
      if (call.name === "txn.begin") return textResult({ txn: "txn-1" });
      if (call.name === "files.read") return deviceRefusal("files.read: no such file: txn_ended.txt");
      return defaultHandler(call);
    };
    await expect(callTool(grant, "files.read", { path: "txn_ended.txt" })).rejects.toMatchObject({
      message: "files.read: no such file: txn_ended.txt"
    });
    expect(names()).toEqual(["terminal.create", "txn.begin", "files.read"]);
  });

  it("surfaces a hidden session create failure with the device's sentence", async () => {
    handler = (call) => {
      if (call.name === "terminal.create") {
        return deviceRefusal("terminal.create: too_many_sessions: the device already holds 16 live sessions; close one first");
      }
      return defaultHandler(call);
    };
    await expect(callTool(grant, "files.list", {})).rejects.toMatchObject({
      message: "terminal.create: too_many_sessions: the device already holds 16 live sessions; close one first",
      fromDevice: true
    });
    expect(names()).toEqual(["terminal.create"]);
  });

  it("surfaces a txn.begin failure with the device's sentence and sends no action", async () => {
    handler = (call) => {
      if (call.name === "terminal.create") return textResult({ id: "work-1" });
      if (call.name === "txn.begin") {
        return deviceRefusal("txn.begin: too_many_txns: too many transactions are open on this device; end one first");
      }
      return defaultHandler(call);
    };
    await expect(callTool(grant, "files.list", {})).rejects.toMatchObject({
      message: "txn.begin: too_many_txns: too many transactions are open on this device; end one first",
      fromDevice: true
    });
    // No gated close is attempted: the session is kept for the next begin.
    expect(names()).toEqual(["terminal.create", "txn.begin"]);
    expect(calls.some((call) => call.name === "files.list")).toBe(false);
  });

  it("keeps a freshly created hidden session when its begin fails, and reuses it on the next call", async () => {
    let creates = 0;
    let begins = 0;
    handler = (call) => {
      if (call.name === "terminal.create") {
        creates += 1;
        return textResult({ id: `work-${creates}` });
      }
      if (call.name === "txn.begin") {
        begins += 1;
        if (begins === 1) {
          return deviceRefusal("txn.begin: too_many_txns: too many transactions are open on this device; end one first");
        }
        return textResult({ txn: "txn-recovered" });
      }
      return defaultHandler(call);
    };
    await expect(callTool(grant, "files.list", {})).rejects.toMatchObject({
      message: "txn.begin: too_many_txns: too many transactions are open on this device; end one first"
    });
    expect(names()).toEqual(["terminal.create", "txn.begin"]);

    await callTool(grant, "files.list", {});
    expect(creates).toBe(1);
    expect(calls.filter((call) => call.name === "terminal.create")).toHaveLength(1);
    expect(calls.filter((call) => call.name === "txn.begin").map((call) => call.args.session)).toEqual([
      "work-1",
      "work-1"
    ]);
    expect(calls.at(-1)?.args).toEqual({ txn: "txn-recovered" });
    expect(calls.some((call) => call.name === "terminal.close")).toBe(false);
  });

  it("surfaces the device's sentence when a fresh hidden session dies before its begin", async () => {
    handler = (call) => {
      if (call.name === "terminal.create") return textResult({ id: "work-1" });
      if (call.name === "txn.begin") {
        return deviceRefusal("txn.begin: unknown_session: that session is unknown or has been closed");
      }
      return defaultHandler(call);
    };
    await expect(callTool(grant, "files.list", {})).rejects.toMatchObject({
      message: "txn.begin: unknown_session: that session is unknown or has been closed",
      fromDevice: true
    });
    expect(names()).toEqual(["terminal.create", "txn.begin"]);
    expect(calls.some((call) => call.name === "files.list")).toBe(false);
  });

  it("replaces a hidden session that died before its transaction could be re-begun", async () => {
    let creates = 0;
    let begins = 0;
    let lists = 0;
    handler = (call) => {
      if (call.name === "terminal.create") {
        creates += 1;
        return textResult({ id: `work-${creates}` });
      }
      if (call.name === "txn.begin") {
        begins += 1;
        if (call.args.session === "work-1" && begins === 1) return textResult({ txn: "txn-1" });
        if (call.args.session === "work-1") {
          return deviceRefusal("txn.begin: unknown_session: that session is unknown or has been closed");
        }
        return textResult({ txn: "txn-work-2" });
      }
      if (call.name === "files.list") {
        lists += 1;
        if (lists === 1) return deviceRefusal("files.list: txn_ended: that transaction has ended; begin a new one");
        return textResult([{ name: "ok", kind: "file", len: 0 }]);
      }
      return defaultHandler(call);
    };
    const answer = await callTool(grant, "files.list", {});
    expect(JSON.parse(answer)).toEqual([{ name: "ok", kind: "file", len: 0 }]);
    expect(names()).toEqual([
      "terminal.create",
      "txn.begin",
      "files.list",
      "txn.begin",
      "terminal.create",
      "txn.begin",
      "files.list"
    ]);
    expect(calls.filter((call) => call.name === "terminal.create").map((call) => call.args.goal)).toEqual([
      PAGE_TXN_SESSION_GOAL,
      PAGE_TXN_SESSION_GOAL
    ]);
    expect(calls.filter((call) => call.name === "files.list").map((call) => call.args.txn)).toEqual([
      "txn-1",
      "txn-work-2"
    ]);
  });
});

describe("the hidden session never reaches the page's terminal list", () => {
  it("filters the goal-marked hidden row and our own hidden id from a full list and a delta", async () => {
    handler = (call) => {
      if (call.name === "terminal.list") {
        if (call.args.sinceRev !== undefined) {
          return textResult({ rev: 7, items: [{ id: "work-1", kind: "pty" }, { id: "op-1", kind: "pty" }], removed: [] });
        }
        return textResult([
          { id: "work-1", kind: "pty", goal: { text: PAGE_TXN_SESSION_GOAL } },
          { id: "work-2", kind: "pty", goal: { text: PAGE_TXN_SESSION_GOAL } },
          { id: "op-1", kind: "pty", goal: { text: "the operator's terminal session" } }
        ]);
      }
      return defaultHandler(call);
    };
    // Establish the umbrella, so `work-1` is also in the page's own hidden-id set.
    await callTool(grant, "files.list", {});

    const full = JSON.parse(await callTool(grant, "terminal.list", {}));
    expect(full).toEqual([{ id: "op-1", kind: "pty", goal: { text: "the operator's terminal session" } }]);
    const delta = JSON.parse(await callTool(grant, "terminal.list", { sinceRev: 6 }));
    expect(delta).toEqual({ rev: 7, items: [{ id: "op-1", kind: "pty" }], removed: [] });
    // terminal.list itself is ExemptRead: neither list call carried a txn.
    for (const call of calls.filter((entry) => entry.name === "terminal.list")) {
      expect(call.args).not.toHaveProperty("txn");
    }
  });

  it("leaves a list without the hidden row byte-for-byte untouched", async () => {
    const rows = [{ id: "op-1", kind: "pty" }];
    handler = (call) => (call.name === "terminal.list" ? textResult(rows) : defaultHandler(call));
    expect(await callTool(grant, "terminal.list", {})).toBe(JSON.stringify(rows));
  });

  it("keys the hidden id by device: A's in-flight hidden session-1 cannot hide B's real session-1", async () => {
    const deviceA: Grant = { deviceId: "device-a", envelope: null };
    const deviceB: Grant = { deviceId: "device-b", envelope: null };
    let releaseWrite!: () => void;
    const writeGate = new Promise<void>((resolve) => {
      releaseWrite = resolve;
    });
    let writeStarted!: () => void;
    const started = new Promise<void>((resolve) => {
      writeStarted = resolve;
    });
    handler = async (call) => {
      if (call.name === "terminal.create") return textResult({ id: "session-1" });
      if (call.name === "txn.begin") return textResult({ txn: `txn-${call.deviceId}` });
      if (call.name === "terminal.close") return textResult({ closed: true });
      if (call.name === "files.list") return textResult([]);
      if (call.name === "files.write") {
        writeStarted();
        await writeGate;
        return textResult({ path: "x", bytes: 1 });
      }
      if (call.name === "terminal.list") {
        return textResult(
          call.deviceId === "device-b"
            ? [{ id: "session-1", kind: "pty", started_at_ms: 1, goal: { text: "the operator's terminal session" } }]
            : [{ id: "session-1", kind: "pty", started_at_ms: 1, goal: { text: PAGE_TXN_SESSION_GOAL } }]
        );
      }
      return defaultHandler(call);
    };

    await callTool(deviceA, "files.list", {});
    const write = callTool(deviceA, "files.write", { path: "x", content: "y" });
    await started;
    // The device switch unmounts A's workspace and asks for cleanup, but A's write is still in
    // flight, so the close is deferred and A's hidden `session-1` is still remembered for A.
    void releasePageTxn("device-a", { reason: "device-switch" });
    expect(calls.some((call) => call.name === "terminal.close")).toBe(false);

    // B's own real `session-1` (a different device, same per-device id) must stay visible.
    const bRows = JSON.parse(await callTool(deviceB, "terminal.list", {}));
    expect(bRows).toEqual([
      { id: "session-1", kind: "pty", started_at_ms: 1, goal: { text: "the operator's terminal session" } }
    ]);
    // A row without its goal is still filtered by the id — but only on the device that owns it.
    const idOnly = [{ id: "session-1", kind: "pty" }];
    expect(filterPageSessions(idOnly, "device-b")).toEqual(idOnly);
    expect(filterPageSessions(idOnly, "device-a")).toEqual([]);
    // A's own list still hides A's hidden session while its release waits.
    expect(JSON.parse(await callTool(deviceA, "terminal.list", {}))).toEqual([]);

    // Once A's in-flight work settles, cleanup closes A's session and B's remains untouched.
    releaseWrite();
    await write;
    await vi.waitFor(() =>
      expect(calls.some((call) => call.name === "terminal.close" && call.deviceId === "device-a")).toBe(true)
    );
    expect(JSON.parse(await callTool(deviceB, "terminal.list", {}))).toEqual(bRows);
  });

  it("exposes the row predicate for the workspace's own filter", () => {
    const rows = [
      { id: "work-1", kind: "pty", goal: { text: PAGE_TXN_SESSION_GOAL } },
      { id: "op-1", kind: "pty", goal: { text: "the operator's terminal session" } }
    ];
    expect(filterPageSessions(rows)).toEqual([rows[1]]);
    expect(filterPageSessions([{ id: "x", kind: "pty" }])).toEqual([{ id: "x", kind: "pty" }]);
    // Without a device, an id-only row is never hidden by a module-global id set: only the goal
    // marks a hidden session, and callers that know their device pass it.
    expect(filterPageSessions([{ id: "x", kind: "pty" }], "device-x")).toEqual([{ id: "x", kind: "pty" }]);
  });
});

describe("an explicit txn is the caller's own transaction", () => {
  it("does not create an umbrella or retry a caller-owned txn failure", async () => {
    handler = (call) => {
      if (call.name === "files.write") {
        return deviceRefusal("files.write: txn_ended: that transaction has ended; begin a new one");
      }
      return defaultHandler(call);
    };
    await expect(
      callTool(grant, "files.write", { path: "a", content: "b", txn: "caller-txn" })
    ).rejects.toBeInstanceOf(ToolError);
    expect(names()).toEqual(["files.write"]);
    expect(calls[0].args.txn).toBe("caller-txn");
  });
});
