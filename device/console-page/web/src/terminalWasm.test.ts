// THE ORACLE FOR THE TERMINAL MIGRATION.
//
// `terminal.ts`'s pure decisions now come from wasm (`terminal_*` in device/console-logic). This
// file keeps the pre-migration TypeScript verbatim as the oracle and asserts the migrated code
// answers exactly the same for a matrix of (status, statusText, body text) shapes. The oracle is a
// copy on purpose: it must not import the code it judges, and it outlives the deleted originals.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { callTool, ToolError, type Grant, type ToolDelivery } from "./terminal";
import {
  terminalDefaultDelivery,
  terminalNotJson,
  terminalToolFailure
} from "./logic";

const grant: Grant = { deviceId: "device-1", envelope: null };

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

const PRE_SEND_CODES = new Set(["device not connected", "device reconnecting", "device busy"]);

function oracleConsoleFailure(code: string): string {
  switch (code) {
    case "device not connected": return "this machine is not connected; connect it, then try again";
    case "device reconnecting": return "this machine is reconnecting; try again in a moment";
    case "device busy": return "this machine is busy; try again in a moment";
    case "device disconnected": return "the machine disconnected before the console heard the result";
    case "device timeout": return "the console stopped waiting for the machine";
    case "device did not answer": return "the machine accepted the request but did not answer before the console stopped waiting";
    default: return code;
  }
}

function oracleNotJson(text: string, status: number): string {
  const trimmed = text.trim();
  if (trimmed.startsWith("<")) {
    return `the edge answered this call with a web page, not the console (HTTP ${status})`;
  }
  const firstLine = trimmed.split("\n")[0].trim();
  if (firstLine !== "" && trimmed.length <= 80) return firstLine;
  return `the answer was not JSON (HTTP ${status})`;
}

function oracleDefaultDelivery(fromDevice: boolean, status: number): ToolDelivery {
  return fromDevice || (status >= 400 && status < 500) ? "answered" : "outcome_unknown";
}

function oracleToolFailure(fromDevice: boolean, delivery: ToolDelivery, sentence: string): string {
  if (!fromDevice && delivery === "not_sent") {
    return "the console did not send this call to the machine: " + sentence;
  }
  if (!fromDevice && delivery === "outcome_unknown") {
    return "the call's outcome is unknown; the machine may still be working. Check the record before trying again. " + sentence;
  }
  return sentence;
}

type OracleOutcome =
  | { ok: true; value: string }
  | {
      ok: false;
      message: string;
      status: number;
      code: number | null;
      fromDevice: boolean;
      delivery: ToolDelivery;
      resultData?: unknown;
    };

/** The old `callTool` body, transcribed one branch at a time. */
function oracleCallTool(status: number, statusText: string, text: string): OracleOutcome {
  const ok = status >= 200 && status < 300;
  let body: any = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    return {
      ok: false,
      message: oracleNotJson(text, status),
      status,
      code: null,
      fromDevice: false,
      delivery: oracleDefaultDelivery(false, status)
    };
  }
  const content = body?.result?.content;
  const first = typeof content?.[0]?.text === "string" ? content[0].text : undefined;
  if (body?.result?.isError) {
    return {
      ok: false,
      message: first ?? "the machine refused",
      status,
      code: null,
      fromDevice: true,
      delivery: "answered",
      resultData: body.result.structuredContent
    };
  }
  if (body?.error) {
    if (typeof body.error === "string") {
      const delivery: ToolDelivery = status === 503 && body.delivery === "not_sent" && PRE_SEND_CODES.has(body.error)
        ? "not_sent"
        : status >= 400 && status < 500 ? "answered" : "outcome_unknown";
      return { ok: false, message: oracleConsoleFailure(body.error), status, code: null, fromDevice: false, delivery };
    }
    const code = typeof body.error.code === "number" ? body.error.code : null;
    const message = typeof body.error.message === "string" ? body.error.message : JSON.stringify(body.error);
    return { ok: false, message, status, code, fromDevice: status < 500, delivery: status < 500 ? "answered" : "outcome_unknown" };
  }
  if (!ok) {
    return {
      ok: false,
      message: `${status} ${statusText}`,
      status,
      code: null,
      fromDevice: false,
      delivery: oracleDefaultDelivery(false, status)
    };
  }
  return { ok: true, value: first ?? "" };
}

// ── The harness ─────────────────────────────────────────────────────────────────────────────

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
  fetchMock = vi.fn();
  vi.stubGlobal("fetch", fetchMock);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

async function actualOutcome(reply: Reply): Promise<OracleOutcome> {
  fetchMock.mockResolvedValue(answer(reply));
  try {
    return { ok: true, value: await callTool(grant, "terminal.list", {}) };
  } catch (error) {
    expect(error).toBeInstanceOf(ToolError);
    const failure = error as ToolError;
    return {
      ok: false,
      message: failure.message,
      status: failure.status,
      code: failure.code,
      fromDevice: failure.fromDevice,
      delivery: failure.delivery,
      resultData: failure.resultData
    };
  }
}

// ── The matrix ─────────────────────────────────────────────────────────────────────────────

const cases: Array<Reply & { name: string }> = [
  { name: "result text", text: JSON.stringify({ result: { content: [{ type: "text", text: "hello" }] } }) },
  { name: "empty result object", text: JSON.stringify({ result: {} }) },
  { name: "empty body", text: "" },
  { name: "literal null body", text: "null" },
  { name: "content reached by JS index access on an object", text: JSON.stringify({ result: { content: { "0": { text: "obj-content" } } } }) },
  { name: "non-string text", text: JSON.stringify({ result: { content: [{ text: 7 }] } }) },
  { name: "isError true", text: JSON.stringify({ result: { isError: true, content: [{ text: "no such session" }] } }) },
  { name: "isError string truthy", text: JSON.stringify({ result: { isError: "yes", content: [{ text: "no such session" }] } }) },
  { name: "isError empty object truthy", text: JSON.stringify({ result: { isError: {}, content: [{ text: "no such session" }] } }) },
  { name: "isError 1 truthy, no text", text: JSON.stringify({ result: { isError: 1, content: [{ text: 7 }] } }) },
  { name: "isError false", text: JSON.stringify({ result: { isError: false, content: [{ text: "fine" }] } }) },
  { name: "non-object result", text: JSON.stringify({ result: "oops" }) },
  { name: "pre-send proof", status: 503, text: JSON.stringify({ error: "device not connected", delivery: "not_sent", message: "private credential must stay hidden" }) },
  { name: "pre-send code without proof", status: 503, text: JSON.stringify({ error: "device busy" }) },
  { name: "unknown code carrying the label", status: 503, text: JSON.stringify({ error: "edge_unavailable", delivery: "not_sent" }) },
  { name: "4xx string code with additive message", status: 403, text: JSON.stringify({ error: "grant_expired", message: "private credential must stay hidden" }) },
  { name: "5xx known code", status: 502, text: JSON.stringify({ error: "device disconnected" }) },
  { name: "object error", text: JSON.stringify({ error: { code: -32003, message: "the device is busy" } }) },
  { name: "object error with wrong types", status: 500, text: JSON.stringify({ error: { code: "x", message: 5 } }) },
  { name: "empty-string error is falsy", status: 500, text: JSON.stringify({ error: "" }) },
  { name: "empty-array error is truthy", status: 500, text: JSON.stringify({ error: [] }) },
  { name: "zero error is falsy", status: 503, text: JSON.stringify({ error: 0 }) },
  { name: "no error on a 404", status: 404, text: "{}" },
  { name: "no error on a 502", status: 502, text: "null" },
  { name: "object error message empty string", status: 400, text: JSON.stringify({ error: { code: 1, message: "" } }) },
  { name: "device refusal keeps structured facts", text: JSON.stringify({ result: { isError: true, content: [{ text: "x" }], structuredContent: { a: 1 } } }) },
  { name: "web page", text: '<!doctype html><html lang="en">' },
  { name: "proxy line", status: 502, text: "upstream connect error or disconnect/reset before headers" },
  { name: "long garbage", status: 504, text: "x".repeat(200) },
  { name: "multi-line garbage", status: 502, text: "first line\nsecond line here ok" },
  { name: "BOM before markup", text: "\uFEFF<html>" }
];

describe("the wasm terminal decisions match the pre-migration TypeScript", () => {
  it.each(cases)("$name", async ({ name: _name, ...reply }) => {
    expect(await actualOutcome(reply)).toEqual(oracleCallTool(reply.status ?? 200, reply.statusText ?? "OK", reply.text ?? ""));
  });

  it.each([
    '<!doctype html><html lang="en">',
    "\uFEFF<html>",
    "  upstream connect error  ",
    "x".repeat(200),
    "first line\nsecond line here ok",
    "  \n  ",
    `${"x".repeat(78)}😀`,
    `${"x".repeat(79)}😀`
  ])("notJson(%j, 504) matches", (text) => {
    expect(terminalNotJson(text, 504)).toBe(oracleNotJson(text, 504));
  });

  it.each([
    [true, 200], [true, 503], [false, 404], [false, 400], [false, 499],
    [false, 500], [false, 503], [false, 200], [false, 0]
  ])("defaultDelivery(%s, %s) matches", (fromDevice, status) => {
    expect(terminalDefaultDelivery(fromDevice, status)).toBe(oracleDefaultDelivery(fromDevice, status));
  });

  it.each([
    [false, "not_sent"], [false, "outcome_unknown"], [false, "answered"],
    [true, "not_sent"], [true, "outcome_unknown"], [true, "answered"]
  ] as const)("toolFailure(%s, %s) matches", (fromDevice, delivery) => {
    const sentence = "this machine is busy; try again in a moment";
    expect(terminalToolFailure(fromDevice, delivery, sentence))
      .toBe(oracleToolFailure(fromDevice, delivery, sentence));
  });
});
