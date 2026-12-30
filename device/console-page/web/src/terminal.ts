// A terminal through the same channel as everything else: the page calls /mcp, the console proxies to
// the device, the device runs the shell. Nothing here has a second credential, and every keystroke is
// a line in the device's audit.
import { MCP_PATH, principalFetch } from "./api";
import { terminalClassifyBody, terminalDefaultDelivery, terminalNotJson, terminalToolFailure, type TerminalDelivery } from "./logic";
import { runPageTxnCall } from "./terminalTxn";
import { fetchWithTimeout } from "./net/timeouts";
import { GROUP_MCP_PATH, LOCAL_MCP_PATH, transportFor } from "./localDoor";

/**
 * What a page needs to call a device.
 *
 * `envelope` is the legacy signed grant, or null for the operator's own session: the console's
 * `/mcp` route already treats a missing grant as the operator's full authority on the named device.
 * The page no longer mints a one-hour grant just to open a shell.
 */
export type Grant = { deviceId: string; envelope: unknown | null };

/** Whether the Console proved this call was not sent, or its outcome is still unknown. */
export type ToolDelivery = TerminalDelivery;

/** A failed exchange keeps HTTP status, delivery certainty and device result facts separate. */
export class ToolError extends Error {
  constructor(
    message: string,
    /** The HTTP status, or 0 when the browser did not receive an answer. */
    readonly status: number,
    /** The JSON-RPC code, when the console or the device answered with one. */
    readonly code: number | null = null,
    /**
     * True when the sentence is the machine's own answer: a tool refusal (`result.isError`) or a
     * JSON-RPC error object answered by a non-5xx HTTP response. A lost link, a 5xx, or a
     * non-JSON proxy answer stays false.
     */
    readonly fromDevice = false,
    readonly delivery: ToolDelivery = terminalDefaultDelivery(fromDevice, status),
    /** Only a domain reader may validate and consume these structured device facts. */
    readonly resultData: unknown = undefined
  ) {
    super(message);
    this.name = "ToolError";
  }
}

/** A missing response never proves that a side effect did not run. */
export function toolFailure(cause: unknown): string {
  const sentence = cause instanceof Error ? cause.message : String(cause);
  // The `instanceof` gate stays here; the sentence decision is the wasm's.
  if (cause instanceof ToolError) {
    return terminalToolFailure(cause.fromDevice, cause.delivery, sentence);
  }
  return sentence;
}

/**
 * What a call is besides its tool and arguments.
 *
 * `poll` marks the console's own automatic read — the Session card's list refresh, the terminal's
 * fallback read — so the console can leave it out of the audit and the live stream instead of
 * recording the console redrawing what it already shows. A person's action never sets it: the same
 * tool at a click is the page's own call and stays in the record. Only the operator route reads the
 * marker; an AI client's `/mcp/:id` body is its own JSON-RPC request and never carries it.
 */
export type CallOptions = { poll?: boolean };

/**
 * A caller's options plus the page manager's one additive flag.
 *
 * `keepalive` lets a cleanup close (`terminal.close` of the hidden work session) outlive a page
 * that is navigating away; a person's action never sets it. Only `sendToolCall` sees the flag, so
 * the `/mcp` body is unchanged.
 */
export type SendOptions = CallOptions & { keepalive?: boolean };

/**
 * One device tool call (`/mcp` `tools/call`).
 *
 * This is the page's one transport. Required tools that name no session ride the per-device work
 * transaction managed in `terminalTxn.ts` (created lazily, injected as `txn`); every other call —
 * `terminal.*`, `txn.*`, Bootstrap/ExemptRead tools, calls naming a session, calls already carrying
 * `txn` — is sent exactly as given.
 */
export async function callTool(
  grant: Grant,
  name: string,
  args: Record<string, unknown>,
  options: CallOptions = {}
): Promise<string> {
  return runPageTxnCall(grant, name, args, options);
}

/**
 * The raw `/mcp` exchange, without the page's work-transaction umbrella.
 *
 * `callTool` is its only external caller; `terminalTxn.ts` uses it for the umbrella's own
 * `terminal.create`/`txn.begin`/`terminal.close` and for the action calls after injection, so the
 * manager never recurses into itself or tags its own control calls.
 */
export async function sendToolCall(
  grant: Grant,
  name: string,
  args: Record<string, unknown>,
  options: SendOptions = {}
): Promise<string> {
  const transport = transportFor(grant.deviceId);
  const request = { jsonrpc: "2.0", id: 1, method: "tools/call", params: { name, arguments: args } };
  const json = JSON.stringify(request);
  let response: Response;
  try {
    // A tool call is `long`, not `read`: its work IS the wait (a run may execute for its own
    // 10-minute ceiling), and a deadline shorter than that would abort a healthy call.
    if (transport === "local") {
      // The local-first page's same-origin door (design §4): RAW JSON-RPC, no hub envelope, no
      // device_id wrapper, no principal. `POST /api/local/mcp` is the device's own `Caller::Owner`
      // door behind the loopback page gate, so the body is exactly the request an MCP client sends.
      response = await fetchWithTimeout(LOCAL_MCP_PATH, {
        method: "POST",
        ...(options.keepalive ? { keepalive: true } : {}),
        headers: { "content-type": "application/json", accept: "application/json" },
        body: json
      }, "long");
    } else if (transport === "group") {
      // A group machine is reached through this device's group proxy: the proxy authenticates as
      // this machine over the mesh and the host selects the target from `device_id`. The request
      // is the same page envelope the hub `/mcp` door takes, without any operator credential.
      response = await fetchWithTimeout(GROUP_MCP_PATH, {
        method: "POST",
        ...(options.keepalive ? { keepalive: true } : {}),
        headers: { "content-type": "application/json", accept: "application/json" },
        body: JSON.stringify({
          device_id: grant.deviceId,
          ...(options.poll ? { poll: true } : {}),
          request
        })
      }, "long");
    } else {
      // O18: the console's `/mcp` door takes the page principal only in the
      // `x-summrise-principal-credential` header. `principalFetch` is the one place the page attaches
      // it (and wipes a refused principal on 401); the session cookie still rides along by itself.
      response = await principalFetch(MCP_PATH, {
        method: "POST",
        ...(options.keepalive ? { keepalive: true } : {}),
        body: JSON.stringify({
          device_id: grant.deviceId,
          // Omit the field entirely for a session grant: `/mcp` distinguishes absent (operator
          // authority) from present (a legacy grant it must verify).
          ...(grant.envelope === null ? {} : { grant: grant.envelope }),
          ...(options.poll ? { poll: true } : {}),
          request
        })
      }, "long");
    }
  } catch (cause) {
    // Losing the response does not prove that the request failed to reach the device.
    throw new ToolError(cause instanceof Error ? cause.message : String(cause), 0);
  }
  const text = await response.text();
  // A proxy failure comes back as text, not JSON. The shell keeps the parsed body (below) because
  // the device's structured facts cross to `ToolError.resultData` unrespelled.
  let body: any = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    throw new ToolError(terminalNotJson(text, response.status), response.status);
  }
  // Every sentence and delivery certainty is the wasm's decision over (status, parsed body).
  const decision = terminalClassifyBody(response.status, response.statusText, text || "null");
  switch (decision.kind) {
    case "device_error":
      throw new ToolError(
        decision.message ?? "the machine refused",
        response.status,
        null,
        true,
        "answered",
        body?.result?.structuredContent
      );
    case "string_error":
      throw new ToolError(decision.message ?? "", response.status, null, false, decision.delivery);
    case "object_error":
      // A JSON-RPC error over HTTP below 500 is the machine (or its door) answering, not a
      // transport outage; a 5xx object error keeps the unknown-outcome path.
      const answered = decision.delivery === "answered";
      throw new ToolError(
        // A non-string message is the shell's fallback: the whole error, spelled by JSON.stringify.
        decision.message ?? JSON.stringify(body?.error),
        response.status,
        decision.code,
        answered,
        decision.delivery
      );
    case "http_error":
      throw new ToolError(decision.message ?? `${response.status} ${response.statusText}`, response.status);
    case "result":
      return decision.text ?? "";
  }
}
