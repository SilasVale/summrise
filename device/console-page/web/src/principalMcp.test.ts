// O18: the console's `/mcp` door takes the page principal only in the
// `x-summrise-principal-credential` header. `callTool` is the page's one `/mcp` call site
// (`pluginApi`, `forwardApi`, `hostFactsApi`, `memoryApi` and `monitorApi` all call it), so the
// header must ride on its POST — proven for the exact body the door will read — and a 401 must
// wipe the refused principal, exactly as it does for `api.call`. The actual hub-entry path
// (page-door verification, bridge to a target-bound child, remote and self calls) is exercised
// end-to-end by the O23 `mcp_hub` fixture's `page_credential_*` tests.
//
// THE FIRST-LOAD RACE (C5c-6): on a fresh hub-entry sign-in the Session list's first `POST /mcp`
// left before App's background `api.principal.prepare()` answered. The door's 401 wiped the
// holder while the mint was in flight, so `acceptAssertion` later refused with `holder_mismatch`
// and every following call was a credential-less 401. These tests pin the fix: a credential-less
// `/mcp` 401 prepares the principal (sharing the App's in-flight mint) and retries the same call
// once with the freshly built credential; it never wipes a ready holder, and a credential-bearing
// 401 — including the retry — still wipes as O18 requires.
import { webcrypto } from "node:crypto";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api, resetPrincipalCapabilityForTest } from "./api";
import {
  acceptAssertion,
  credentialFor,
  ensureHolder,
  forgetPrincipal,
  holderState,
  PRINCIPAL_CREDENTIAL_HEADER,
  principalState,
  type AssertionEnvelope,
  type SubkeyCertificate
} from "./principal";
import { callTool, ToolError, type Grant } from "./terminal";

const grant: Grant = { deviceId: "device-1", envelope: null };

// A mint's epoch subkey certificate rides the credential as a sibling member; the actual hub
// entry verifies it as part of the page bridge, so the O18 credential shape carries it here too.
const subkeyCertificate: SubkeyCertificate = {
  epoch: 1,
  public_key: "44".repeat(32),
  issued_at_ms: Date.now() - 1_000,
  signature: "55".repeat(64)
};

function assertion(holder: string, expiresAtMs: number): AssertionEnvelope {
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

/// A ready holder with a live assertion, as the page has after its first mint.
async function readyHolder(): Promise<void> {
  const key = await ensureHolder();
  if (key.kind !== "ready") throw new Error(`no holder: ${JSON.stringify(key)}`);
  const refusal = await acceptAssertion(
    assertion(key.publicHex, Date.now() + 10 * 60 * 1000),
    subkeyCertificate
  );
  expect(refusal).toBeNull();
}

type Reply = {
  status?: number;
  statusText?: string;
  text?: string;
  headers?: Record<string, string>;
};

function answer(reply: Reply = {}): Response {
  const status = reply.status ?? 200;
  const body = reply.text ?? "";
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: reply.statusText ?? "OK",
    headers: new Headers(reply.headers ?? {}),
    text: async () => body
  } as Response;
}

/// The mint's answer for the holder the request named, with the subkey certificate beside it.
function mintAnswer(mintRequest: RequestInit, subkey: SubkeyCertificate | null = subkeyCertificate): Response {
  const body = JSON.parse(String(mintRequest.body)) as { holder: string };
  return answer({
    text: JSON.stringify(assertion(body.holder, Date.now() + 10 * 60 * 1000)),
    headers: subkey === null ? {} : { "x-summrise-subkey": JSON.stringify(subkey) }
  });
}

function toolAnswer(text: string): Response {
  return answer({
    text: JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      result: { content: [{ type: "text", text }] }
    })
  });
}

function unauthorized(): Response {
  return answer({
    status: 401,
    statusText: "Unauthorized",
    text: JSON.stringify({ error: "unauthorized" })
  });
}

const mcpBody = {
  device_id: "device-1",
  request: {
    jsonrpc: "2.0",
    id: 1,
    method: "tools/call",
    params: { name: "terminal.list", arguments: {} }
  }
};

let fetchMock: ReturnType<typeof vi.fn>;

beforeEach(() => {
  forgetPrincipal();
  resetPrincipalCapabilityForTest();
  vi.stubGlobal("crypto", webcrypto);
  fetchMock = vi.fn();
  vi.stubGlobal("fetch", fetchMock);
});

afterEach(() => {
  forgetPrincipal();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function headersOf(init: RequestInit): Record<string, string> {
  return init.headers as Record<string, string>;
}

/** The path sequence the mock fetch was handed, in order. */
function paths(calls: [string, RequestInit][]): string[] {
  return calls.map(([path]) => path);
}

/** Parse the credential header and check it is proven for `method`/`path`/`body`. */
async function presentedFor(
  init: RequestInit,
  path: string,
  body: unknown
): Promise<{
  assertion: AssertionEnvelope;
  proof: { proof: { request_hash: string; target: string } };
  subkey?: SubkeyCertificate;
}> {
  const headers = headersOf(init);
  expect(headers["content-type"]).toBe("application/json");
  const raw = headers[PRINCIPAL_CREDENTIAL_HEADER];
  expect(typeof raw).toBe("string");
  const presented = JSON.parse(raw) as {
    assertion: AssertionEnvelope;
    proof: { proof: { request_hash: string; target: string } };
    subkey?: SubkeyCertificate;
  };
  const expected = await credentialFor({ method: "POST", path, body });
  if (expected.kind !== "credential") throw new Error("no credential");
  expect(presented.proof.proof.request_hash).toBe(expected.credential.proof.proof.request_hash);
  expect(presented.proof.proof.target).toMatch(/^page:[0-9a-f]{32}$/);
  return presented;
}

describe("O18: callTool carries the page principal on POST /mcp", () => {
  it("attaches the credential proven for the exact body the door parses", async () => {
    await readyHolder();
    fetchMock.mockResolvedValue(toolAnswer("one session"));

    const text = await callTool(grant, "terminal.list", {});
    expect(text).toBe("one session");
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [path, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(path).toBe("/mcp");
    expect(init.method).toBe("POST");

    const body = JSON.parse(String(init.body)) as unknown;
    expect(body).toEqual(mcpBody);
    const presented = await presentedFor(init, "/mcp", body);
    expect(presented.assertion.assertion.holder).toBe(
      (holderState() as { kind: "ready"; publicHex: string }).publicHex
    );
    expect(presented.subkey).toEqual(subkeyCertificate);
  });

  it("a 401 on the tool call wipes the refused principal", async () => {
    await readyHolder();
    fetchMock.mockResolvedValue(unauthorized());

    let caught: unknown;
    try {
      await callTool(grant, "terminal.list", {});
    } catch (error) {
      caught = error;
    }
    expect(caught).toBeInstanceOf(ToolError);
    // The credential was presented and refused: no retry, and the principal is gone.
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(holderState()).toEqual({ kind: "absent" });
    expect(principalState().assertion.present).toBe(false);
  });
});

describe("the first-load race: a credential-less /mcp 401 prepares and retries once", () => {
  it("mints the holder and assertion, then retries the same request with the credential", async () => {
    expect(holderState()).toEqual({ kind: "absent" });
    let mcpCalls = 0;
    fetchMock.mockImplementation(async (path: string, init: RequestInit) => {
      if (path === "/mcp") {
        mcpCalls += 1;
        return mcpCalls === 1 ? unauthorized() : toolAnswer("one session");
      }
      if (path === "/principal/assertion") return mintAnswer(init);
      throw new Error(`unexpected request ${path}`);
    });

    const text = await callTool(grant, "terminal.list", {});
    expect(text).toBe("one session");

    const calls = fetchMock.mock.calls as [string, RequestInit][];
    expect(paths(calls)).toEqual(["/mcp", "/principal/assertion", "/mcp"]);

    // The first /mcp left credential-less — the race itself — and the retry is the same body.
    const [firstPath, firstInit] = calls[0];
    expect(firstPath).toBe("/mcp");
    expect(headersOf(firstInit)[PRINCIPAL_CREDENTIAL_HEADER]).toBeUndefined();
    expect(JSON.parse(String(firstInit.body))).toEqual(mcpBody);

    // The mint named the page's own holder key, and the assertion was accepted for it.
    const mintBody = JSON.parse(String(calls[1][1].body)) as { holder: string; audience: string };
    expect(mintBody.audience).toBe("workspace");
    expect(mintBody.holder).toMatch(/^[0-9a-f]{64}$/);
    const holder = holderState();
    if (holder.kind !== "ready") throw new Error(`no holder: ${JSON.stringify(holder)}`);
    expect(mintBody.holder).toBe(holder.publicHex);
    expect(principalState().assertion.present).toBe(true);

    // The retry carries the credential for the exact body and survives the 200.
    const [, retryInit] = calls[2];
    expect(JSON.parse(String(retryInit.body))).toEqual(mcpBody);
    const presented = await presentedFor(retryInit, "/mcp", mcpBody);
    expect(presented.assertion.assertion.holder).toBe(holder.publicHex);
    expect(presented.subkey).toEqual(subkeyCertificate);
    expect(holderState()).toEqual(holder);
  });

  it("shares the App's in-flight mint when the first /mcp 401 lands before it answers", async () => {
    let releaseMint: () => void = () => undefined;
    const mintGate = new Promise<void>((resolve) => {
      releaseMint = resolve;
    });
    let mcpCalls = 0;
    fetchMock.mockImplementation(async (path: string, init: RequestInit) => {
      if (path === "/mcp") {
        mcpCalls += 1;
        return mcpCalls === 1 ? unauthorized() : toolAnswer("one session");
      }
      if (path === "/principal/assertion") {
        await mintGate;
        return mintAnswer(init);
      }
      throw new Error(`unexpected request ${path}`);
    });

    // App starts its background prepare; the Session list's callTool lands while the mint is in
    // flight. The 401 starts the retry path, which must wait for and share that one mint.
    const preparing = api.principal.prepare();
    const calling = callTool(grant, "terminal.list", {});
    await vi.waitFor(() =>
      expect(paths(fetchMock.mock.calls as [string, RequestInit][])).toEqual([
        "/mcp",
        "/principal/assertion"
      ])
    );

    releaseMint();
    const [, text] = await Promise.all([preparing, calling]);
    expect(text).toBe("one session");

    const calls = fetchMock.mock.calls as [string, RequestInit][];
    expect(paths(calls)).toEqual(["/mcp", "/principal/assertion", "/mcp"]);
    expect(holderState().kind).toBe("ready");
    expect(principalState().assertion.present).toBe(true);
    const retry = await presentedFor(calls[2][1], "/mcp", mcpBody);
    expect(retry.subkey).toEqual(subkeyCertificate);
  });

  it("a credential-less /mcp 401 with the mint refused returns the 401 without retrying or wiping a ready holder", async () => {
    // The holder exists (the key was started) but no assertion was accepted: the console's mint
    // route is unavailable (an older console), so the call stays credential-less and is refused.
    const key = await ensureHolder();
    if (key.kind !== "ready") throw new Error(`no holder: ${JSON.stringify(key)}`);
    expect(principalState().assertion.present).toBe(false);
    fetchMock.mockImplementation(async (path: string) => {
      if (path === "/mcp") return unauthorized();
      if (path === "/principal/assertion") {
        return answer({ status: 404, statusText: "Not Found", text: JSON.stringify({ error: "not_found" }) });
      }
      throw new Error(`unexpected request ${path}`);
    });

    let caught: unknown;
    try {
      await callTool(grant, "terminal.list", {});
    } catch (error) {
      caught = error;
    }
    expect(caught).toBeInstanceOf(ToolError);
    expect((caught as ToolError).status).toBe(401);

    const calls = fetchMock.mock.calls as [string, RequestInit][];
    // One /mcp, one refused mint, no retry, no wipe.
    expect(paths(calls)).toEqual(["/mcp", "/principal/assertion"]);
    expect(headersOf(calls[0][1])[PRINCIPAL_CREDENTIAL_HEADER]).toBeUndefined();
    expect(holderState()).toEqual({ kind: "ready", publicHex: key.publicHex, privateKey: key.privateKey });
    expect(principalState().assertion.present).toBe(false);
  });

  it("wipes the principal when the credential-bearing retry is refused with 401", async () => {
    fetchMock.mockImplementation(async (path: string, init: RequestInit) => {
      if (path === "/mcp") return unauthorized();
      if (path === "/principal/assertion") return mintAnswer(init);
      throw new Error(`unexpected request ${path}`);
    });

    let caught: unknown;
    try {
      await callTool(grant, "terminal.list", {});
    } catch (error) {
      caught = error;
    }
    expect(caught).toBeInstanceOf(ToolError);
    expect((caught as ToolError).status).toBe(401);

    const calls = fetchMock.mock.calls as [string, RequestInit][];
    expect(paths(calls)).toEqual(["/mcp", "/principal/assertion", "/mcp"]);
    expect(typeof headersOf(calls[2][1])[PRINCIPAL_CREDENTIAL_HEADER]).toBe("string");
    // The retry presented a credential and the door still refused it: the principal goes.
    expect(holderState()).toEqual({ kind: "absent" });
    expect(principalState().assertion.present).toBe(false);
  });

  it("leaves a cookie-path call headerless and single-shot when no holder ever started", async () => {
    // A console that answers `/mcp` on the cookie path never triggers a mint at all.
    fetchMock.mockResolvedValue(toolAnswer("one session"));
    await callTool(grant, "terminal.list", {});
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [path, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(path).toBe("/mcp");
    const headers = headersOf(init);
    expect(headers[PRINCIPAL_CREDENTIAL_HEADER]).toBeUndefined();
    expect(headers["content-type"]).toBe("application/json");
    expect(holderState()).toEqual({ kind: "absent" });
  });

  it("a non-/mcp 401 still ends the page principal with the session", async () => {
    // A credential-less call on any other path keeps the session-expiry wipe: the session itself
    // was refused, so the holder that was being prepared for it must not outlive it.
    const key = await ensureHolder();
    if (key.kind !== "ready") throw new Error(`no holder: ${JSON.stringify(key)}`);
    fetchMock.mockResolvedValue(unauthorized());

    await expect(api.session()).rejects.toThrow();
    const [path, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(path).toBe("/session");
    expect(headersOf(init)[PRINCIPAL_CREDENTIAL_HEADER]).toBeUndefined();
    expect(holderState()).toEqual({ kind: "absent" });
  });
});

describe("capability-gated prepare: the real hub mints before the first /mcp", () => {
  function healthAnswer(features?: Record<string, number>): Response {
    return answer({
      text: JSON.stringify({
        version: "0.3.42",
        devices: 1,
        ...(features === undefined ? {} : { features })
      })
    });
  }

  it("prepares the principal before /mcp when /health advertises assertion support", async () => {
    fetchMock.mockImplementation(async (path: string, init: RequestInit) => {
      if (path === "/health") return healthAnswer({ assertion: 1 });
      if (path === "/principal/assertion") return mintAnswer(init);
      if (path === "/mcp") return toolAnswer("one session");
      throw new Error(`unexpected request ${path}`);
    });

    await api.health();
    const text = await callTool(grant, "terminal.list", {});
    expect(text).toBe("one session");

    // The first /mcp already carries the credential: no credential-less 401 on the real hub.
    const calls = fetchMock.mock.calls as [string, RequestInit][];
    expect(paths(calls)).toEqual(["/health", "/principal/assertion", "/mcp"]);
    const [, mcpInit] = calls[2];
    expect(JSON.parse(String(mcpInit.body))).toEqual(mcpBody);
    const presented = await presentedFor(mcpInit, "/mcp", mcpBody);
    expect(presented.subkey).toEqual(subkeyCertificate);
    expect(holderState().kind).toBe("ready");
    expect(principalState().assertion.present).toBe(true);
  });

  it("waits for an in-flight /health probe, then prepares before the first /mcp", async () => {
    let releaseHealth: () => void = () => undefined;
    const healthGate = new Promise<void>((resolve) => {
      releaseHealth = resolve;
    });
    fetchMock.mockImplementation(async (path: string, init: RequestInit) => {
      if (path === "/health") {
        await healthGate;
        return healthAnswer({ assertion: 1 });
      }
      if (path === "/principal/assertion") return mintAnswer(init);
      if (path === "/mcp") return toolAnswer("one session");
      throw new Error(`unexpected request ${path}`);
    });

    // The page's health probe is in flight when the Session list's first /mcp arrives: the call
    // waits for the capability decision instead of sending a credential-less request.
    const probing = api.health();
    const calling = callTool(grant, "terminal.list", {});
    await vi.waitFor(() =>
      expect(paths(fetchMock.mock.calls as [string, RequestInit][])).toEqual(["/health"])
    );

    releaseHealth();
    const [, text] = await Promise.all([probing, calling]);
    expect(text).toBe("one session");

    const calls = fetchMock.mock.calls as [string, RequestInit][];
    expect(paths(calls)).toEqual(["/health", "/principal/assertion", "/mcp"]);
    const presented = await presentedFor(calls[2][1], "/mcp", mcpBody);
    expect(presented.subkey).toEqual(subkeyCertificate);
  });

  it("stays on the headerless cookie path when /health advertises no assertion support", async () => {
    fetchMock.mockImplementation(async (path: string) => {
      if (path === "/health") return healthAnswer();
      if (path === "/mcp") return toolAnswer("one session");
      throw new Error(`unexpected request ${path}`);
    });

    await api.health();
    const text = await callTool(grant, "terminal.list", {});
    expect(text).toBe("one session");

    // Old console: no mint request, no credential, exactly the old cookie path.
    const calls = fetchMock.mock.calls as [string, RequestInit][];
    expect(paths(calls)).toEqual(["/health", "/mcp"]);
    expect(headersOf(calls[1][1])[PRINCIPAL_CREDENTIAL_HEADER]).toBeUndefined();
    expect(holderState()).toEqual({ kind: "absent" });
  });

  it("waits out an in-flight /health probe that answers no assertion support, then stays headerless", async () => {
    let releaseHealth: () => void = () => undefined;
    const healthGate = new Promise<void>((resolve) => {
      releaseHealth = resolve;
    });
    fetchMock.mockImplementation(async (path: string) => {
      if (path === "/health") {
        await healthGate;
        return healthAnswer();
      }
      if (path === "/mcp") return toolAnswer("one session");
      throw new Error(`unexpected request ${path}`);
    });

    const probing = api.health();
    const calling = callTool(grant, "terminal.list", {});
    await vi.waitFor(() =>
      expect(paths(fetchMock.mock.calls as [string, RequestInit][])).toEqual(["/health"])
    );

    releaseHealth();
    const [, text] = await Promise.all([probing, calling]);
    expect(text).toBe("one session");

    const calls = fetchMock.mock.calls as [string, RequestInit][];
    expect(paths(calls)).toEqual(["/health", "/mcp"]);
    expect(headersOf(calls[1][1])[PRINCIPAL_CREDENTIAL_HEADER]).toBeUndefined();
    expect(holderState()).toEqual({ kind: "absent" });
  });
});
