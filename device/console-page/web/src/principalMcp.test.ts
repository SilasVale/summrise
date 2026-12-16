// O18: the console's `/mcp` door takes the page principal only in the
// `x-summrise-principal-credential` header. `callTool` is the page's one `/mcp` call site
// (`pluginApi`, `forwardApi`, `hostFactsApi`, `memoryApi` and `monitorApi` all call it), so the
// header must ride on its POST — proven for the exact body the door will read — and a 401 must
// wipe the refused principal, exactly as it does for `api.call`. The actual hub-entry path
// (page-door verification, bridge to a target-bound child, remote and self calls) is exercised
// end-to-end by the O23 `mcp_hub` fixture's `page_credential_*` tests.
import { webcrypto } from "node:crypto";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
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

type Reply = { status?: number; statusText?: string; text?: string };

function answer(reply: Reply = {}): Response {
  const status = reply.status ?? 200;
  const body = reply.text ?? "";
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: reply.statusText ?? "OK",
    text: async () => body
  } as Response;
}

let fetchMock: ReturnType<typeof vi.fn>;

beforeEach(() => {
  forgetPrincipal();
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

describe("O18: callTool carries the page principal on POST /mcp", () => {
  it("attaches the credential proven for the exact body the door parses", async () => {
    await readyHolder();
    fetchMock.mockResolvedValue(
      answer({
        text: JSON.stringify({
          jsonrpc: "2.0",
          id: 1,
          result: { content: [{ type: "text", text: "one session" }] }
        })
      })
    );

    const text = await callTool(grant, "terminal.list", {});
    expect(text).toBe("one session");
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [path, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(path).toBe("/mcp");
    expect(init.method).toBe("POST");

    const headers = headersOf(init);
    expect(headers["content-type"]).toBe("application/json");
    const raw = headers[PRINCIPAL_CREDENTIAL_HEADER];
    expect(typeof raw).toBe("string");
    const presented = JSON.parse(raw) as {
      assertion: AssertionEnvelope;
      proof: { proof: { request_hash: string; target: string } };
      subkey?: SubkeyCertificate;
    };
    expect(presented.assertion.assertion.holder).toBe(
      (holderState() as { kind: "ready"; publicHex: string }).publicHex
    );
    expect(presented.subkey).toEqual(subkeyCertificate);

    // The request hash is the one the device recomputes over `method\npath\ncanonical(body)`: a
    // proof built for the call body, not for some earlier or empty one.
    const body = JSON.parse(String(init.body)) as unknown;
    expect(body).toEqual({
      device_id: "device-1",
      request: {
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: { name: "terminal.list", arguments: {} }
      }
    });
    const expected = await credentialFor({ method: "POST", path: "/mcp", body });
    if (expected.kind !== "credential") throw new Error("no credential");
    expect(presented.proof.proof.request_hash).toBe(expected.credential.proof.proof.request_hash);
    expect(presented.proof.proof.target).toMatch(/^page:[0-9a-f]{32}$/);
  });

  it("a 401 on the tool call wipes the refused principal", async () => {
    await readyHolder();
    fetchMock.mockResolvedValue(
      answer({ status: 401, text: JSON.stringify({ error: "unauthorized" }) })
    );

    let caught: unknown;
    try {
      await callTool(grant, "terminal.list", {});
    } catch (error) {
      caught = error;
    }
    expect(caught).toBeInstanceOf(ToolError);
    // The principal is gone: the key, the assertion and the page door are not kept for a retry
    // the door already refused.
    expect(holderState()).toEqual({ kind: "absent" });
    expect(principalState().assertion.present).toBe(false);
  });

  it("leaves a cookie-path call headerless when no holder ever started", async () => {
    fetchMock.mockResolvedValue(
      answer({ text: JSON.stringify({ jsonrpc: "2.0", id: 1, result: { content: [] } }) })
    );
    await callTool(grant, "terminal.list", {});
    const [, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    const headers = headersOf(init);
    expect(headers[PRINCIPAL_CREDENTIAL_HEADER]).toBeUndefined();
    expect(headers["content-type"]).toBe("application/json");
  });
});
